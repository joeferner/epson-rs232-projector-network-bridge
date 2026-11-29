//! Home Assistant, over MQTT 5 with discovery.
//!
//! One task holds one connection to the broker named in `[mqtt]`. On
//! connect it publishes, retained, a discovery config per entity under
//! `<prefix>/<component>/epson-<mac>/<key>/config`; Home Assistant builds a
//! device from them with nothing configured on its side. It re-announces
//! when Home Assistant restarts (`<prefix>/status` = `online`).
//!
//! # Topics
//!
//! Everything else is under `epson/<hostname>`:
//!
//! | Topic | Direction | Payload |
//! |---|---|---|
//! | `…/status` | out, retained, also the will | `online` / `offline` |
//! | `…/state` | out, retained | one JSON object, every field below |
//! | `…/power/set` | in | `ON` / `OFF` |
//! | `…/source/set` | in | a source label: `HDMI1`, `HDMI2`, … |
//! | `…/mute/set` | in | `ON` / `OFF` |
//!
//! State is one object rather than a topic per entity because its fields
//! are read together and change together; each entity picks its field out
//! with a `value_template`. It is published when anything in it changes,
//! and once a minute regardless.
//!
//! The state is retained, unlike the weather station's readings: a
//! projector's power state is not a measurement that goes stale, and a Home
//! Assistant that restarts should not show "unknown" until the next change.
//! Whether the bridge itself is up is what `…/status` and its will are for.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::convert::Infallible;
use core::fmt::{self, Write as _};
use core::num::NonZero;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_futures::select::{Either, select};
use embassy_net::Stack;
use embassy_net::dns::{self, DnsQueryType};
use embassy_net::tcp::{ConnectError, TcpSocket};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esc_vp21::{PowerStatus, Source};
use rust_mqtt::buffer::AllocBuffer;
use rust_mqtt::client::event::Event;
use rust_mqtt::client::options::{
    ConnectOptions, DisconnectOptions, PublicationOptions, SubscriptionOptions, TopicReference,
    WillOptions,
};
use rust_mqtt::client::{Client, MqttError};
use rust_mqtt::config::KeepAlive;
use rust_mqtt::types::{MqttBinary, MqttString, TopicFilter, TopicName};

use crate::config::Mqtt;
use crate::projector::{self, Request};

const KEEP_ALIVE: NonZero<u16> = NonZero::new(60).unwrap();
const MAX_PACKET: NonZero<u32> = NonZero::new(4096).unwrap();
const SOCKET_BUFFER: usize = 2048;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(500);
/// State is republished at least this often, changed or not.
const HEARTBEAT: Duration = Duration::from_secs(60);

/// The sources offered in Home Assistant's select: the inputs the 5030UB
/// actually has. The HTTP API accepts the longer legacy list.
const SELECTABLE: &[u8] = &[0x30, 0xa0, 0x10, 0x20, 0x41];

const SUBSCRIBE_MAXIMUM: usize = 2;
const RECEIVE_MAXIMUM: usize = 1;
const SEND_MAXIMUM: usize = 1;

type Session<'a, 'c, 's> = Client<
    'a,
    'c,
    TcpSocket<'s>,
    AllocBuffer,
    SUBSCRIBE_MAXIMUM,
    RECEIVE_MAXIMUM,
    SEND_MAXIMUM,
    0,
    0,
    0,
    0,
>;
type ClientError<'c> = MqttError<'c, 0>;

static CONNECTED: AtomicBool = AtomicBool::new(false);

/// Whether the broker connection is up, for the status API.
pub fn connected() -> bool {
    CONNECTED.load(Ordering::Relaxed)
}

/// Every topic this board uses, built once.
struct Topics {
    /// `epson-<mac>`: the device's identity in Home Assistant. The MAC
    /// rather than the hostname, so a rename keeps the device's history.
    id: String,
    hostname: &'static str,
    prefix: &'static str,
    root: String,
    status: String,
    state: String,
    commands: String,
    home_assistant_status: String,
}

impl Topics {
    fn new(settings: &Mqtt<'static>, hostname: &'static str, mac: [u8; 6]) -> Self {
        let mut id = String::from("epson-");
        for byte in mac {
            let _ = write!(id, "{byte:02x}");
        }
        let root = format!("epson/{hostname}");
        Topics {
            id,
            hostname,
            prefix: settings.discovery_prefix,
            status: format!("{root}/status"),
            state: format!("{root}/state"),
            commands: format!("{root}/+/set"),
            home_assistant_status: format!("{}/status", settings.discovery_prefix),
            root,
        }
    }

    /// Discovery configs: `(topic, payload)` per entity.
    fn configs(&self) -> Vec<(String, String)> {
        let device = format!(
            r#""device":{{"identifiers":["{id}"],"name":"Epson projector","manufacturer":"Epson","model":"Home Cinema 5030UB","sw_version":"{version}","configuration_url":"http://{host}.local/"}},"availability_topic":"{status}","state_topic":"{state}""#,
            id = self.id,
            version = crate::VERSION,
            host = self.hostname,
            status = self.status,
            state = self.state,
        );
        let mut options = String::new();
        for (i, label) in SELECTABLE
            .iter()
            .filter_map(|&code| Source::from_code(code))
            .map(|s| s.label)
            .enumerate()
        {
            if i > 0 {
                options.push(',');
            }
            let _ = write!(options, "\"{label}\"");
        }
        let entity = |component: &str, key: &str, body: String| {
            (
                format!("{}/{component}/{}/{key}/config", self.prefix, self.id),
                format!(
                    r#"{{"unique_id":"{id}-{key}","object_id":"{host}_{key}",{body},{device}}}"#,
                    id = self.id,
                    host = self.hostname,
                ),
            )
        };
        let root = &self.root;
        alloc::vec![
            entity(
                "switch",
                "power",
                format!(
                    r#""name":"Power","icon":"mdi:projector","command_topic":"{root}/power/set","value_template":"{{{{ value_json.power }}}}","payload_on":"ON","payload_off":"OFF""#
                ),
            ),
            entity(
                "select",
                "source",
                format!(
                    r#""name":"Source","icon":"mdi:video-input-hdmi","command_topic":"{root}/source/set","value_template":"{{{{ value_json.source }}}}","options":[{options}]"#
                ),
            ),
            entity(
                "switch",
                "mute",
                format!(
                    r#""name":"Picture mute","icon":"mdi:projector-off","command_topic":"{root}/mute/set","value_template":"{{{{ value_json.mute }}}}","payload_on":"ON","payload_off":"OFF""#
                ),
            ),
            entity(
                "sensor",
                "power_status",
                String::from(
                    r#""name":"Power status","icon":"mdi:power-settings","value_template":"{{ value_json.power_status }}""#
                ),
            ),
            entity(
                "sensor",
                "lamp_hours",
                String::from(
                    r#""name":"Lamp hours","icon":"mdi:lightbulb-on-outline","unit_of_measurement":"h","device_class":"duration","state_class":"total_increasing","entity_category":"diagnostic","value_template":"{{ value_json.lamp_hours }}""#
                ),
            ),
            entity(
                "sensor",
                "error_code",
                String::from(
                    r#""name":"Error code","icon":"mdi:alert-circle-outline","entity_category":"diagnostic","value_template":"{{ value_json.error_code }}""#
                ),
            ),
            entity(
                "binary_sensor",
                "link",
                String::from(
                    r#""name":"Serial link","device_class":"connectivity","entity_category":"diagnostic","value_template":"{{ value_json.link }}","payload_on":"ON","payload_off":"OFF""#
                ),
            ),
        ]
    }
}

/// The state object, from the projector's snapshot.
///
/// `None` fields are JSON `null`, which Home Assistant shows as unknown:
/// the source and mute are unknown while the lamp is off, since the
/// projector will not say.
fn state_json(s: &projector::Snapshot) -> String {
    let on_off = |on: bool| if on { "\"ON\"" } else { "\"OFF\"" };
    let power = s.power.map(|p| on_off(p.is_on())).unwrap_or("null");
    let power_status = s
        .power
        .map(|p| format!("\"{}\"", PowerStatus::label(p)))
        .unwrap_or_else(|| String::from("null"));
    let source = match s.source {
        Some(code) => match Source::from_code(code) {
            Some(source) => format!("\"{}\"", source.label),
            None => format!("\"{code:02X}\""),
        },
        None => String::from("null"),
    };
    let mute = s.mute.map(on_off).unwrap_or("null");
    let lamp = s
        .lamp_hours
        .map(|h| format!("{h}"))
        .unwrap_or_else(|| String::from("null"));
    let error = s
        .error_code
        .map(|c| format!("\"{c:02X}\""))
        .unwrap_or_else(|| String::from("null"));
    format!(
        r#"{{"power":{power},"power_status":{power_status},"source":{source},"mute":{mute},"lamp_hours":{lamp},"error_code":{error},"link":{link}}}"#,
        link = on_off(s.adapter && s.reachable),
    )
}

#[embassy_executor::task]
pub async fn mqtt_task(
    stack: Stack<'static>,
    settings: Mqtt<'static>,
    hostname: &'static str,
    mac: [u8; 6],
) -> ! {
    let topics = Topics::new(&settings, hostname, mac);
    let mut retry = FIRST_RETRY;
    loop {
        stack.wait_config_up().await;
        let mut connected = false;
        let error = session(stack, &settings, &topics, &mut connected).await;
        CONNECTED.store(false, Ordering::Relaxed);
        if connected {
            retry = FIRST_RETRY;
            logln!(
                "mqtt: connection lost ({error}); reconnecting in {} s",
                retry.as_secs()
            );
        } else {
            logln!(
                "mqtt: could not connect to {}:{} ({error}); trying again in {} s",
                settings.host,
                settings.port,
                retry.as_secs()
            );
        }
        Timer::after(retry).await;
        if !connected {
            retry = (retry * 2).min(MAX_RETRY);
        }
    }
}

enum Error {
    Resolve(dns::Error),
    NoAddress,
    Connect(ConnectError),
    ConnectTimeout,
    Topic,
    Mqtt(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Resolve(e) => write!(f, "name did not resolve: {e:?}"),
            Error::NoAddress => f.write_str("name resolved to no IPv4 address"),
            Error::Connect(e) => write!(f, "TCP connect failed: {e:?}"),
            Error::ConnectTimeout => f.write_str("TCP connect timed out"),
            Error::Topic => f.write_str("a topic built from the settings is not valid"),
            Error::Mqtt(e) => write!(f, "{e}"),
        }
    }
}

async fn session(
    stack: Stack<'static>,
    settings: &Mqtt<'_>,
    topics: &Topics,
    connected: &mut bool,
) -> Error {
    let Some(status) = topic(&topics.status) else {
        return Error::Topic;
    };
    let (Some(home_assistant), Some(commands)) = (
        filter(&topics.home_assistant_status),
        filter(&topics.commands),
    ) else {
        return Error::Topic;
    };
    let Ok(client_id) = MqttString::from_str(&topics.id) else {
        return Error::Topic;
    };

    let will = WillOptions::new(
        status.as_borrowed(),
        MqttBinary::from_slice_unchecked(b"offline"),
    )
    .retain();
    let options = ConnectOptions::new()
        .clean_start()
        .keep_alive(KeepAlive::Seconds(KEEP_ALIVE))
        .maximum_packet_size(MAX_PACKET)
        .will(will);

    let address = match stack.dns_query(settings.host, DnsQueryType::A).await {
        Ok(addresses) => match addresses.first() {
            Some(&address) => address,
            None => return Error::NoAddress,
        },
        Err(e) => return Error::Resolve(e),
    };

    let mut rx = [0u8; SOCKET_BUFFER];
    let mut tx = [0u8; SOCKET_BUFFER];
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
    socket.set_timeout(Some(Duration::from_secs(
        u64::from(KEEP_ALIVE.get()) * 3 / 2,
    )));
    match with_timeout(CONNECT_TIMEOUT, socket.connect((address, settings.port))).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Error::Connect(e),
        Err(_) => {
            socket.abort();
            return Error::ConnectTimeout;
        }
    }

    let mut buffer = AllocBuffer;
    let mut client = Session::new(&mut buffer);
    let Err(failure) = converse(
        &mut client,
        socket,
        &options,
        client_id,
        status.as_borrowed(),
        [home_assistant, commands],
        settings,
        topics,
        connected,
    )
    .await;

    let fatal = matches!(
        failure,
        MqttError::Network(_)
            | MqttError::Server
            | MqttError::Alloc
            | MqttError::Disconnect { .. }
            | MqttError::EnhancedAuthFailed(_)
            | MqttError::RecoveryRequired
    );
    let error = Error::Mqtt(format!("{failure:?}"));
    let socket = if fatal {
        client.abort().await.ok()
    } else {
        client.disconnect(&DisconnectOptions::new()).await.ok()
    };
    if let Some(mut socket) = socket {
        socket.abort();
        let _ = with_timeout(Duration::from_secs(1), socket.flush()).await;
    }
    error
}

#[allow(clippy::too_many_arguments)]
async fn converse<'c, 's>(
    client: &mut Session<'_, 'c, 's>,
    socket: TcpSocket<'s>,
    options: &ConnectOptions<'_>,
    client_id: MqttString<'_>,
    status: TopicName<'_>,
    filters: [TopicFilter<'_>; 2],
    settings: &Mqtt<'_>,
    topics: &Topics,
    connected: &mut bool,
) -> Result<Infallible, ClientError<'c>> {
    client
        .connect(socket, options, Some(client_id.as_borrowed()))
        .await?;
    *connected = true;
    CONNECTED.store(true, Ordering::Relaxed);
    logln!(
        "mqtt: connected to {}:{} as {}",
        settings.host,
        settings.port,
        topics.id
    );

    for filter in filters {
        client
            .subscribe(filter, &SubscriptionOptions::new())
            .await?;
    }
    client
        .publish(
            &PublicationOptions::new(TopicReference::Name(status)).retain(),
            "online".into(),
        )
        .await?;
    announce(client, topics).await?;

    let keep_alive = match client.shared_config().keep_alive {
        KeepAlive::Seconds(seconds) => Duration::from_secs(u64::from(seconds.get())),
        KeepAlive::Infinite => Duration::from_secs(u64::from(KEEP_ALIVE.get())),
    };
    let ping_every = keep_alive / 2;
    let mut next_ping = Instant::now() + ping_every;
    let mut next_tick = Instant::now();
    let mut published: Option<(u32, Instant)> = None;

    loop {
        match select(client.poll_header(), Timer::at(next_tick)).await {
            Either::First(header) => {
                let event = client.poll_body(header?).await?;
                if handle(event, topics) {
                    logln!("mqtt: Home Assistant started; announcing again");
                    announce(client, topics).await?;
                    published = None;
                }
            }
            Either::Second(()) => {
                let now = Instant::now();
                next_tick = now + TICK;
                if now >= next_ping {
                    client.ping().await?;
                    next_ping = now + ping_every;
                }
                let snapshot = projector::snapshot();
                let due = match published {
                    None => true,
                    Some((generation, at)) => {
                        generation != snapshot.generation || now >= at + HEARTBEAT
                    }
                };
                if due {
                    publish(client, &topics.state, &state_json(&snapshot), true).await?;
                    published = Some((snapshot.generation, now));
                }
            }
        }
    }
}

async fn announce<'c>(
    client: &mut Session<'_, 'c, '_>,
    topics: &Topics,
) -> Result<(), ClientError<'c>> {
    for (topic, payload) in topics.configs() {
        publish(client, &topic, &payload, true).await?;
    }
    Ok(())
}

async fn publish<'c>(
    client: &mut Session<'_, 'c, '_>,
    topic_name: &str,
    payload: &str,
    retain: bool,
) -> Result<(), ClientError<'c>> {
    let Some(name) = topic(topic_name) else {
        logln!("mqtt: not a topic MQTT allows: {topic_name}");
        return Ok(());
    };
    let mut options = PublicationOptions::new(TopicReference::Name(name));
    if retain {
        options = options.retain();
    }
    client.publish(&options, payload.into()).await?;
    Ok(())
}

/// Acts on an incoming message. `true` when Home Assistant announced it has
/// (re)started, which is the cue to announce again.
fn handle(event: Event<'_, 0, 0>, topics: &Topics) -> bool {
    match event {
        Event::Publish(publish) => {
            let Some(name) = publish.topic.name() else {
                return false;
            };
            let name: &MqttString<'_> = name.as_ref();
            let name = name.as_str();
            let message = &*publish.message;
            if name == topics.home_assistant_status {
                return message == b"online" && !publish.retain;
            }
            // A retained command would replay on every reconnect.
            if publish.retain {
                return false;
            }
            if let Some(request) = command(name, message, &topics.root) {
                logln!(
                    "mqtt: {name} {:?} -> {request:?}",
                    core::str::from_utf8(message).unwrap_or("?")
                );
                projector::request(request);
            } else {
                logln!(
                    "mqtt: ignored {name} {:?}",
                    core::str::from_utf8(message).unwrap_or("?")
                );
            }
        }
        Event::Suback(suback) if suback.reason_code.is_erroneous() => {
            logln!(
                "mqtt: broker refused a subscription ({:?})",
                suback.reason_code
            );
        }
        _ => {}
    }
    false
}

/// A command topic and payload as a [`Request`].
fn command(topic: &str, payload: &[u8], root: &str) -> Option<Request> {
    let key = topic
        .strip_prefix(root)?
        .strip_prefix('/')?
        .strip_suffix("/set")?;
    let payload = core::str::from_utf8(payload).ok()?.trim();
    let on_off = || match payload {
        p if p.eq_ignore_ascii_case("ON") => Some(true),
        p if p.eq_ignore_ascii_case("OFF") => Some(false),
        _ => None,
    };
    match key {
        "power" => on_off().map(Request::Power),
        "mute" => on_off().map(Request::Mute),
        "source" => Source::from_label(payload)
            .or_else(|| Source::from_api_name(payload))
            .map(|s| Request::Source(s.code)),
        _ => None,
    }
}

fn topic(name: &str) -> Option<TopicName<'_>> {
    TopicName::new(MqttString::from_str(name).ok()?)
}

fn filter(name: &str) -> Option<TopicFilter<'_>> {
    TopicFilter::new(MqttString::from_str(name).ok()?)
}
