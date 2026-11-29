//! Home Assistant, over MQTT 5 with discovery.
//!
//! The session itself (connecting with a will, a retained `online`,
//! re-announcing when Home Assistant restarts, keep-alive, reconnecting) is
//! [`rpi_kickstart::mqtt`]'s, shared with the IR receiver board. This is
//! what is particular to the projector: a discovery config per entity under
//! `<prefix>/<component>/epson-<mac>/<key>/config`, the state, and the
//! commands.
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
use core::fmt::Write as _;

use embassy_net::Stack;
use embassy_time::{Duration, Instant, Timer};
use esc_vp21::{PowerStatus, Source};
use rpi_kickstart::mqtt::{self, Board, Device, Json, Message, MqttConfig, Topics};

use crate::projector::{self, Request};

/// The device's name in Home Assistant when `[mqtt] device_name` is not set.
pub const DEFAULT_DEVICE_NAME: &str = "Epson projector";

/// How often the state is checked for changes.
const TICK: Duration = Duration::from_millis(500);
/// State is republished at least this often, changed or not.
const HEARTBEAT: Duration = Duration::from_secs(60);

/// The sources offered in Home Assistant's select: the inputs the 5030UB
/// actually has. The HTTP API accepts the longer legacy list.
const SELECTABLE: &[u8] = &[0x30, 0xa0, 0x10, 0x20, 0x41];

/// Whether the broker connection is up, for the status API.
pub fn connected() -> bool {
    mqtt::connected()
}

/// The projector, as the session sees it.
struct Projector {
    root: String,
    state: String,
    device_name: &'static str,
    next_tick: Instant,
    /// The snapshot generation last published, and when.
    published: Option<(u32, Instant)>,
}

impl Board for Projector {
    fn discovery(&mut self, topics: &Topics) -> Vec<Message> {
        // Discovery goes out on every (re)connect and Home Assistant
        // restart; the state follows it straight away.
        self.published = None;

        let device = Device {
            name: self.device_name,
            manufacturer: "Epson",
            model: "Home Cinema 5030UB",
            sw_version: crate::VERSION,
            ..Device::DEFAULT
        };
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
            let _ = write!(options, "{}", Json(label));
        }
        let state = Json(&self.state);
        let root = &self.root;
        let entity = |component: &str, key: &str, fields: String| {
            topics.entity(
                component,
                key,
                &format!(r#""state_topic":{state},{fields}"#),
                &device,
            )
        };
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

    fn subscriptions(&self, _topics: &Topics) -> Vec<String> {
        alloc::vec![format!("{}/+/set", self.root)]
    }

    /// The state when it has changed, and once a minute regardless.
    async fn next(&mut self) -> Message {
        loop {
            // The only await: cancelled here, nothing is lost.
            Timer::at(self.next_tick).await;
            let now = Instant::now();
            self.next_tick = now + TICK;
            let snapshot = projector::snapshot();
            let due = match self.published {
                None => true,
                Some((generation, at)) => {
                    generation != snapshot.generation || now >= at + HEARTBEAT
                }
            };
            if due {
                self.published = Some((snapshot.generation, now));
                return Message::retained(self.state.clone(), state_json(&snapshot));
            }
        }
    }

    fn on_message(&mut self, topic: &str, payload: &[u8], retained: bool) {
        // A retained command would replay on every reconnect.
        if retained {
            return;
        }
        let text = core::str::from_utf8(payload).unwrap_or("?");
        match command(topic, payload, &self.root) {
            Some(request) => {
                logln!("mqtt: {topic} {text:?} -> {request:?}");
                projector::request(request);
            }
            None => logln!("mqtt: ignored {topic} {text:?}"),
        }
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
    config: MqttConfig<'static>,
    hostname: &'static str,
    mac: [u8; 6],
) -> ! {
    let topics = Topics::new("epson", hostname, mac, &config);
    let mut board = Projector {
        root: topics.root.clone(),
        state: topics.topic("state"),
        device_name: config.device_name.unwrap_or(DEFAULT_DEVICE_NAME),
        next_tick: Instant::now(),
        published: None,
    };
    mqtt::run(stack, &config, &topics, &mut board).await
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
