//! The HTTP server.
//!
//! # The legacy API, unchanged
//!
//! `GET /api/v1/status`, `POST /api/v1/power` and `POST /api/v1/source` are
//! the Linux bridge's routes with the Linux bridge's JSON, because Node-RED
//! (`basement-entertainment.json`) and the basement controller
//! (`rooms/basement/src/projector.rs`) both call them. That includes the
//! awkward parts those clients were written around:
//!
//! - **Errors are `200 OK`** with a `{"message": …}` body. Clients tell
//!   success from failure by the body's shape; a 500 here would be a change
//!   they were not written for.
//! - **Requests wait on the projector.** Status is read live, and a power
//!   command returns once the projector has started the change, which can
//!   take tens of seconds.
//! - Names are camelCase (`lampOn`, `input3Hdmi`); see `esc_vp21`.
//!
//! # The rest
//!
//! `GET /api/v1/bridge` (everything known, cached, without touching the
//! serial port), `POST /api/v1/mute`, the settings (`/api/v1/config`),
//! restart, OTA upload, and the pages under `/WWW`.

use alloc::string::String;

use embassy_net::Stack;
use embassy_time::{Duration, Instant};
use esc_vp21::{PowerStatus, SOURCES, Source};
use picoserve::Router;
use picoserve::extract::Json as JsonBody;
use picoserve::response::{IntoResponse, Json, StatusCode};
use picoserve::routing::{get, post, post_service};
use rpi_kickstart::config::{MqttSettings, SyslogSettings, unspanned};
use rpi_kickstart::console::Level;
use rpi_kickstart::site::Site;
use rpi_kickstart::{ota, web};
use rpi_loader_ota::Format;
use serde::{Deserialize, Serialize};

use crate::config;
use crate::projector;
use crate::storage;

/// Web server tasks, each holding one socket. A page load is a burst of
/// four or five requests, and a legacy power command can hold one task for
/// tens of seconds.
pub const POOL_SIZE: usize = 6;

/// The OTA bundle format: `EPSN` bundles only, so another board's update
/// is refused.
pub const OTA_FORMAT: Format = Format {
    magic: *b"EPSN",
    max_entries: 32,
};

static SERVE: web::ServeConfig = web::ServeConfig {
    server: picoserve::Config::new(picoserve::Timeouts {
        // A legacy `PWR ON` can hold a request for up to the projector's
        // 100 s worst case; the client's own timeout is what should end it.
        write: Duration::from_secs(120),
        // OTA bundles are megabytes over a 10 Mbit link with pauses for
        // the card.
        read_request: Duration::from_secs(300),
        ..web::TIMEOUTS
    })
    .keep_connection_alive(),
    ..web::ServeConfig::DEFAULT
};

// `pool_size` is a literal: the task macro defines a `POOL_SIZE` of its own
// and naming ours there is a const cycle. The assertion keeps them equal.
const _: () = assert!(POOL_SIZE == 6);
#[embassy_executor::task(pool_size = 6)]
pub async fn web_task(id: usize, stack: Stack<'static>, site: &'static Site) -> ! {
    let app = Router::from_service(web::SiteFiles(site))
        .route("/api/v1/status", get(legacy_status))
        .route("/api/v1/power", post(legacy_power))
        .route("/api/v1/source", post(legacy_source))
        .route("/api/v1/mute", post(mute))
        .route("/api/v1/bridge", get(bridge))
        .route("/api/v1/config", get(settings).post(save_settings))
        .route("/api/v1/restart", post(restart))
        .route("/api/v1/log", get(web::console_log))
        .route("/api/v1/debug/serial", post(debug_serial))
        .route(
            "/api/v1/ota",
            post_service(
                ota::OtaUpload::new(&storage::CARD, &OTA_FORMAT, &REBOOT)
                    .max_bundle(ota::MAX_BUNDLE),
            ),
        );
    web::serve(id, stack, &app, &SERVE).await
}

/// The legacy error body.
#[derive(Serialize)]
struct ErrorResponse {
    message: String,
}

/// The legacy success body for commands: `{}`.
#[derive(Serialize)]
struct EmptyResponse {}

/// A legacy route's body: what it was asked for, or `{"message": …}`.
/// Untagged, so each serializes exactly as the Linux bridge's did.
#[derive(Serialize)]
#[serde(untagged)]
enum Legacy<T> {
    Ok(T),
    Err(ErrorResponse),
}

type LegacyReply<T> = (StatusCode, Legacy<T>);

/// One response type per route, whichever arm produced the body.
fn respond<T: Serialize>((status, body): LegacyReply<T>) -> impl IntoResponse {
    Json(body).into_response().with_status_code(status)
}

fn ok<T>(body: T) -> LegacyReply<T> {
    (StatusCode::OK, Legacy::Ok(body))
}

/// A failure at the projector: `200 OK`, as the legacy API always did.
fn failed<T>(context: &str, e: impl core::fmt::Display) -> LegacyReply<T> {
    logln!("http: {context}: {e}");
    (
        StatusCode::OK,
        Legacy::Err(ErrorResponse {
            message: alloc::format!("{e}"),
        }),
    )
}

/// A request that makes no sense: a real 422, as axum gave for an unknown
/// enum value.
fn unprocessable<T>(message: String) -> LegacyReply<T> {
    (StatusCode::new(422), Legacy::Err(ErrorResponse { message }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LegacyStatus {
    power_status: &'static str,
    power: &'static str,
    source: Option<String>,
}

fn power_word(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// A source code as the legacy API names it. A code with no legacy name is
/// reported as its hex code, rather than failing the request as the Linux
/// bridge did.
fn source_name(code: u8) -> String {
    match Source::from_code(code) {
        Some(source) => String::from(source.api_name),
        None => alloc::format!("{code:02X}"),
    }
}

async fn legacy_status() -> impl IntoResponse {
    respond(legacy_status_inner().await)
}

async fn legacy_status_inner() -> LegacyReply<LegacyStatus> {
    match projector::status().await {
        Ok((power, source)) => ok(LegacyStatus {
            power_status: power.api_name(),
            power: power_word(power.is_on()),
            source: source.map(source_name),
        }),
        Err(e) => failed("status", e),
    }
}

#[derive(Deserialize)]
struct PowerRequest {
    power: heapless::String<8>,
}

async fn legacy_power(JsonBody(request): JsonBody<PowerRequest>) -> impl IntoResponse {
    respond(legacy_power_inner(request).await)
}

async fn legacy_power_inner(request: PowerRequest) -> LegacyReply<EmptyResponse> {
    let on = match request.power.as_str() {
        "on" => true,
        "off" => false,
        other => return unprocessable(alloc::format!("power is `on` or `off`, not {other:?}")),
    };
    match projector::set_power(on).await {
        Ok(()) => ok(EmptyResponse {}),
        Err(e) => failed("power", e),
    }
}

#[derive(Deserialize)]
struct SourceRequest {
    source: heapless::String<24>,
}

async fn legacy_source(JsonBody(request): JsonBody<SourceRequest>) -> impl IntoResponse {
    respond(legacy_source_inner(request).await)
}

async fn legacy_source_inner(request: SourceRequest) -> LegacyReply<EmptyResponse> {
    let Some(source) = Source::from_api_name(&request.source) else {
        return unprocessable(alloc::format!(
            "unknown source {:?}",
            request.source.as_str()
        ));
    };
    match projector::set_source(source.code).await {
        Ok(()) => ok(EmptyResponse {}),
        Err(e) => failed("source", e),
    }
}

#[derive(Deserialize)]
struct MuteRequest {
    mute: bool,
}

async fn mute(JsonBody(request): JsonBody<MuteRequest>) -> impl IntoResponse {
    respond(mute_inner(request).await)
}

async fn mute_inner(request: MuteRequest) -> LegacyReply<EmptyResponse> {
    match projector::set_mute(request.mute).await {
        Ok(()) => ok(EmptyResponse {}),
        Err(e) => failed("mute", e),
    }
}

#[derive(Serialize)]
struct SourceView {
    code: u8,
    name: &'static str,
    label: &'static str,
}

#[derive(Serialize)]
struct BridgeStatus {
    version: &'static str,
    uptime_seconds: u64,
    hostname: &'static str,
    mqtt_connected: bool,
    serial_adapter: bool,
    projector_reachable: bool,
    /// Seconds since the projector last answered.
    age_seconds: Option<u64>,
    power_status: Option<&'static str>,
    power_label: Option<&'static str>,
    power: Option<&'static str>,
    source: Option<String>,
    source_label: Option<&'static str>,
    lamp_hours: Option<u32>,
    error_code: Option<u8>,
    mute: Option<bool>,
    sources: alloc::vec::Vec<SourceView>,
}

async fn bridge() -> impl IntoResponse {
    let s = projector::snapshot();
    Json(BridgeStatus {
        version: crate::VERSION,
        uptime_seconds: Instant::now().as_secs(),
        hostname: crate::hostname(),
        mqtt_connected: crate::mqtt::connected(),
        serial_adapter: s.adapter,
        projector_reachable: s.reachable,
        age_seconds: s
            .updated
            .map(|at| Instant::now().saturating_duration_since(at).as_secs()),
        power_status: s.power.map(PowerStatus::api_name),
        power_label: s.power.map(PowerStatus::label),
        power: s.power.map(|p| power_word(p.is_on())),
        source: s.source.map(source_name),
        source_label: s
            .source
            .and_then(Source::from_code)
            .map(|source| source.label),
        lamp_hours: s.lamp_hours,
        error_code: s.error_code,
        mute: s.mute,
        sources: SOURCES
            .iter()
            .map(|s| SourceView {
                code: s.code,
                name: s.api_name,
                label: s.label,
            })
            .collect(),
    })
}

#[derive(Serialize)]
struct SettingsView {
    hostname: String,
    mqtt_host: String,
    mqtt_port: String,
    mqtt_discovery_prefix: String,
    mqtt_device_name: String,
    syslog_host: String,
    syslog_port: String,
    syslog_level: String,
}

async fn settings() -> impl IntoResponse {
    let view = config::current().map(|config| SettingsView {
        hostname: String::from(config.hostname),
        mqtt_host: config
            .mqtt
            .map(|m| String::from(m.host))
            .unwrap_or_default(),
        mqtt_port: config
            .mqtt
            .map(|m| alloc::format!("{}", m.port))
            .unwrap_or_default(),
        mqtt_discovery_prefix: config
            .mqtt
            .map(|m| String::from(m.discovery_prefix))
            .unwrap_or_default(),
        mqtt_device_name: config
            .mqtt
            .and_then(|m| m.device_name)
            .map(String::from)
            .unwrap_or_default(),
        syslog_host: config
            .syslog
            .map(|s| String::from(s.host))
            .unwrap_or_default(),
        syslog_port: config
            .syslog
            .map(|s| alloc::format!("{}", s.port))
            .unwrap_or_default(),
        syslog_level: config
            .syslog
            .map(|s| String::from(level_name(s.level)))
            .unwrap_or_default(),
    });
    let status = if view.is_some() {
        StatusCode::OK
    } else {
        StatusCode::new(503)
    };
    Json(view).into_response().with_status_code(status)
}

#[derive(Deserialize)]
struct SettingsForm {
    #[serde(default)]
    hostname: heapless::String<70>,
    #[serde(default)]
    mqtt_host: heapless::String<128>,
    #[serde(default)]
    mqtt_port: heapless::String<8>,
    #[serde(default)]
    mqtt_discovery_prefix: heapless::String<128>,
    #[serde(default)]
    mqtt_device_name: heapless::String<256>,
    #[serde(default)]
    syslog_host: heapless::String<128>,
    #[serde(default)]
    syslog_port: heapless::String<8>,
    #[serde(default)]
    syslog_level: heapless::String<16>,
}

/// The `[syslog]` table's name for `level`.
fn level_name(level: Level) -> &'static str {
    match level {
        Level::Crit => "crit",
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Info => "info",
    }
}

#[derive(Serialize)]
struct SaveOutcome {
    ok: bool,
    note: String,
}

async fn save_settings(JsonBody(form): JsonBody<SettingsForm>) -> impl IntoResponse {
    let (status, outcome) = match apply_settings(&form).await {
        Ok(note) => (StatusCode::OK, SaveOutcome { ok: true, note }),
        Err(note) => (StatusCode::new(400), SaveOutcome { ok: false, note }),
    };
    if outcome.ok {
        logln!("config: saved; a restart applies it");
    } else {
        logln!("config: save refused -- {}", outcome.note);
    }
    Json(outcome).into_response().with_status_code(status)
}

async fn apply_settings(form: &SettingsForm) -> Result<String, String> {
    let Some(current) = config::current() else {
        return Err(String::from("settings are not loaded on this board"));
    };
    let host = form.mqtt_host.trim();
    let mqtt = if host.is_empty() {
        None
    } else {
        let port = match form.mqtt_port.trim() {
            "" => None,
            port => Some(unspanned(port.parse::<u16>().map_err(|_| {
                alloc::format!("MQTT port is not a number from 1 to 65535: {port:?}")
            })?)),
        };
        let prefix = form.mqtt_discovery_prefix.trim();
        let device_name = form.mqtt_device_name.trim();
        Some(MqttSettings {
            port,
            discovery_prefix: (!prefix.is_empty()).then(|| unspanned(String::from(prefix))),
            device_name: (!device_name.is_empty()).then(|| unspanned(String::from(device_name))),
            ..MqttSettings::new(host)
        })
    };
    let syslog_host = form.syslog_host.trim();
    let syslog = if syslog_host.is_empty() {
        None
    } else {
        let port = match form.syslog_port.trim() {
            "" => None,
            port => Some(unspanned(port.parse::<u16>().map_err(|_| {
                alloc::format!("syslog port is not a number from 1 to 65535: {port:?}")
            })?)),
        };
        let level = form.syslog_level.trim();
        Some(SyslogSettings {
            port,
            level: (!level.is_empty()).then(|| unspanned(String::from(level))),
            ..SyslogSettings::new(syslog_host)
        })
    };
    let hostname = match form.hostname.trim() {
        "" => current.hostname,
        name => name,
    };
    let file = config::File {
        hostname: Some(unspanned(String::from(hostname))),
        mqtt,
        syslog,
    };
    match storage::CARD
        .with(|volume| config::save(volume, &file))
        .await
    {
        Some(Ok(saved)) => config::install(saved),
        Some(Err(e)) => return Err(e.note()),
        None => return Err(config::SaveError::NoCard.note()),
    }
    Ok(String::from(
        "Saved to the card. Restart the board to apply it.",
    ))
}

#[derive(Deserialize)]
struct RawRequest {
    /// Sent as-is; `\r` in the JSON string is a carriage return.
    data: heapless::String<64>,
    #[serde(default)]
    listen_ms: Option<u32>,
}

#[derive(Serialize)]
struct RawReply {
    sent: usize,
    received_hex: String,
    received_text: String,
    error: Option<String>,
}

/// Writes raw bytes to the serial port and returns what came back, for
/// loopback tests. Holds the port for `listen_ms` (default 500, max 5000).
async fn debug_serial(JsonBody(request): JsonBody<RawRequest>) -> impl IntoResponse {
    let listen = Duration::from_millis(u64::from(request.listen_ms.unwrap_or(500).min(5000)));
    let (received, error) = match projector::raw(request.data.as_bytes(), listen).await {
        Ok(bytes) => (bytes, None),
        Err(e) => (alloc::vec::Vec::new(), Some(alloc::format!("{e}"))),
    };
    let mut hex = String::new();
    for b in &received {
        let _ = core::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x} "));
    }
    Json(RawReply {
        sent: request.data.len(),
        received_hex: String::from(hex.trim_end()),
        received_text: String::from_utf8_lossy(&received).into_owned(),
        error,
    })
}

async fn restart() -> impl IntoResponse {
    logln!("restart: asked for over HTTP");
    REBOOT.request(rpi_loader_ota::Report::default());
    Json(SaveOutcome {
        ok: true,
        note: String::from("Restarting. This page goes quiet for about half a minute."),
    })
}

static REBOOT: ota::Reboot = ota::Reboot::new();

/// Reboots when OTA or the restart route asks.
#[embassy_executor::task]
pub async fn reboot_task() -> ! {
    REBOOT.wait().await;
    rpi_hal::power::reboot()
}
