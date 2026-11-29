//! `epson.toml`, the board's settings file on the SD card.
//!
//! Read once at boot, and rewritten whole by the settings page. A value that
//! is wrong is reported with its line and column and the whole file falls
//! back to defaults, so a typo costs the MQTT connection, not the bridge: the
//! HTTP API and the projector link run either way.

use alloc::string::String;
use core::cell::RefCell;

use critical_section::Mutex;
use rpi_kickstart::config::{self as settings, At, Invalid, Problem, Spanned, value};

use crate::storage::Volume;

/// The settings file's name at the root of the card.
pub const CONFIG_FILE: &str = "epson.toml";

/// Larger than any real settings file, and small enough that a corrupt one
/// is refused rather than read into the heap.
pub const TEXT_MAX: usize = 16 * 1024;

/// The host name used when the file names none: `epson.local` over mDNS,
/// and the name in the DHCP lease.
pub const DEFAULT_HOSTNAME: &str = "epson";

static CURRENT: Mutex<RefCell<Option<Config<'static>>>> = Mutex::new(RefCell::new(None));

/// Makes `config` the one [`current`] returns. Called at boot and after a
/// save; a save does not change what the running board is doing, which
/// takes a restart.
pub fn install(config: Config<'static>) {
    critical_section::with(|cs| {
        CURRENT.borrow_ref_mut(cs).replace(config);
    });
}

/// The settings on the card, as last read or saved. `None` until boot has
/// read them.
pub fn current() -> Option<Config<'static>> {
    critical_section::with(|cs| *CURRENT.borrow_ref(cs))
}

/// The checked settings.
#[derive(Clone, Copy)]
pub struct Config<'a> {
    pub hostname: &'a str,
    pub mqtt: Option<Mqtt<'a>>,
}

impl Default for Config<'_> {
    fn default() -> Self {
        Config {
            hostname: DEFAULT_HOSTNAME,
            mqtt: None,
        }
    }
}

/// The MQTT broker Home Assistant reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mqtt<'a> {
    pub host: &'a str,
    pub port: u16,
    pub discovery_prefix: &'a str,
}

impl Mqtt<'_> {
    pub const DEFAULT_PORT: u16 = 1883;
    pub const DEFAULT_DISCOVERY_PREFIX: &'static str = "homeassistant";
}

/// The file as TOML has it, before checking.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct File {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<Spanned<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mqtt: Option<MqttTable>,
}

/// `[mqtt]`.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct MqttTable {
    pub host: Spanned<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<Spanned<u16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_prefix: Option<Spanned<String>>,
}

impl MqttTable {
    fn check(&self) -> Result<Mqtt<'static>, Problem> {
        let mut mqtt = Mqtt {
            host: leak(value::host(self.host.as_ref()).at(&self.host)?),
            port: Mqtt::DEFAULT_PORT,
            discovery_prefix: Mqtt::DEFAULT_DISCOVERY_PREFIX,
        };
        if let Some(port) = &self.port {
            mqtt.port = match *port.as_ref() {
                0 => Err(Invalid::expected("a port from 1 to 65535")),
                port => Ok(port),
            }
            .at(port)?;
        }
        if let Some(prefix) = &self.discovery_prefix {
            mqtt.discovery_prefix = leak(topic_prefix(prefix.as_ref()).at(prefix)?);
        }
        Ok(mqtt)
    }
}

fn topic_prefix(v: &str) -> Result<&str, Invalid> {
    const EXPECTED: Invalid = Invalid::expected(
        "a topic prefix: printable ASCII with no spaces, no `+` or `#`, and no `/` at either end",
    );
    let v = value::word(v).map_err(|_| EXPECTED)?;
    if v.contains(['+', '#']) || v.starts_with('/') || v.ends_with('/') {
        return Err(EXPECTED);
    }
    Ok(v)
}

/// Parses and checks the file's text.
pub fn parse(text: &[u8]) -> Result<Config<'static>, Problem> {
    let parsed = settings::parse::<File>(text)?;
    for key in &parsed.unknown {
        logln!("config: {CONFIG_FILE}: unknown key `{key}`, ignored");
    }
    check(&parsed.settings)
}

fn check(file: &File) -> Result<Config<'static>, Problem> {
    let mut config = Config::default();
    if let Some(name) = &file.hostname {
        config.hostname = leak(value::label(name.as_ref()).at(name)?);
    }
    if let Some(mqtt) = &file.mqtt {
        config.mqtt = Some(mqtt.check()?);
    }
    Ok(config)
}

/// Settings live for the life of the program; a save leaks one more copy,
/// which at a few dozen bytes per save is not worth a lifetime parameter.
fn leak(value: &str) -> &'static str {
    String::from(value).leak()
}

/// `problem` located in `text`, for the console.
pub fn reason<'a>(problem: &'a Problem, text: &'a [u8]) -> impl core::fmt::Display + 'a {
    problem.report(CONFIG_FILE, text)
}

/// Why a save did not happen.
#[derive(Debug)]
pub enum SaveError {
    Invalid(String),
    Card(String),
    NoCard,
}

impl SaveError {
    /// One sentence for the settings page.
    pub fn note(&self) -> String {
        match self {
            SaveError::Invalid(reason) => reason.clone(),
            SaveError::Card(reason) => alloc::format!("the settings were not saved: {reason}"),
            SaveError::NoCard => String::from("this board has no card mounted"),
        }
    }
}

/// Checks `file` by rendering and re-parsing it, then writes it to the card.
/// Nothing reaches the card that would not load at the next boot.
pub fn save(volume: &mut Volume<'static>, file: &File) -> Result<Config<'static>, SaveError> {
    let text = settings::render(file).map_err(|e| SaveError::Card(alloc::format!("{e}")))?;
    let config = parse(text.as_bytes()).map_err(|problem| {
        SaveError::Invalid(alloc::format!("{}", reason(&problem, text.as_bytes())))
    })?;
    settings::save(volume, CONFIG_FILE, file)
        .map_err(|e| SaveError::Card(alloc::format!("{e}")))?;
    Ok(config)
}
