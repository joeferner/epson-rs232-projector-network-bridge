//! Epson ESC/VP21, the command language on an Epson projector's RS-232 port.
//!
//! The protocol is line-oriented ASCII at 9600 8N1:
//!
//! ```text
//! host:       PWR?\r
//! projector:  PWR=01\r:
//! host:       SOURCE 30\r
//! projector:  :
//! host:       SOURCE?\r          (in standby)
//! projector:  ERR\r:
//! ```
//!
//! Every exchange ends with the projector's `:` prompt. A query is answered
//! by `KEY=VALUE\r` before it, a set command by the prompt alone, and
//! anything refused by `ERR\r`. [`Framer`] turns the byte stream into those
//! [`Reply`]s; [`Command`] builds what goes the other way.
//!
//! See `docs/epson-esc-vp21.md` for the full reference, its sources, and the
//! projector's timing.

#![no_std]

use core::fmt;

/// The terminator ESC/VP21 expects after every command.
pub const TERMINATOR: u8 = b'\r';

/// The projector's prompt: the end of every reply.
pub const PROMPT: u8 = b':';

/// Longest command [`Command::encode`] produces, with its terminator.
pub const COMMAND_MAX: usize = 16;

/// Longest reply line [`Framer`] keeps. Anything longer is cut, and
/// reported as [`Reply::Other`] with what fit.
pub const REPLY_MAX: usize = 32;

/// Something to send to the projector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// A bare terminator. The projector answers with a prompt, which is how
    /// a host checks it is listening before sending anything real.
    Wake,
    /// `PWR?`
    QueryPower,
    /// `PWR ON`
    PowerOn,
    /// `PWR OFF`
    PowerOff,
    /// `SOURCE?`
    QuerySource,
    /// `SOURCE xx`
    SetSource(u8),
    /// `LAMP?`: lamp hours.
    QueryLamp,
    /// `ERR?`: the projector's last error code.
    QueryError,
    /// `MUTE?`: A/V mute.
    QueryMute,
    /// `MUTE ON` / `MUTE OFF`.
    SetMute(bool),
}

impl Command {
    /// The bytes to send, terminator included.
    pub fn encode(self) -> Encoded {
        let mut out = Encoded::new();
        match self {
            Command::Wake => {}
            Command::QueryPower => out.push_str("PWR?"),
            Command::PowerOn => out.push_str("PWR ON"),
            Command::PowerOff => out.push_str("PWR OFF"),
            Command::QuerySource => out.push_str("SOURCE?"),
            Command::SetSource(code) => {
                out.push_str("SOURCE ");
                out.push_hex(code);
            }
            Command::QueryLamp => out.push_str("LAMP?"),
            Command::QueryError => out.push_str("ERR?"),
            Command::QueryMute => out.push_str("MUTE?"),
            Command::SetMute(on) => out.push_str(if on { "MUTE ON" } else { "MUTE OFF" }),
        }
        out.push(TERMINATOR);
        out
    }
}

/// A command's bytes; see [`Command::encode`].
#[derive(Clone, Copy)]
pub struct Encoded {
    buf: [u8; COMMAND_MAX],
    len: usize,
}

impl Encoded {
    fn new() -> Self {
        Encoded {
            buf: [0; COMMAND_MAX],
            len: 0,
        }
    }

    fn push(&mut self, byte: u8) {
        self.buf[self.len] = byte;
        self.len += 1;
    }

    fn push_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            self.push(b);
        }
    }

    fn push_hex(&mut self, value: u8) {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        self.push(DIGITS[usize::from(value >> 4)]);
        self.push(DIGITS[usize::from(value & 0xf)]);
    }

    /// The bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl fmt::Debug for Encoded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Printable, with the terminator shown as `\r`.
        for &b in self.as_bytes() {
            match b {
                b'\r' => f.write_str("\\r")?,
                b => write!(f, "{}", b as char)?,
            }
        }
        Ok(())
    }
}

/// One complete answer from the projector: everything up to and including
/// a prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The prompt alone: a set command accepted, or a [`Command::Wake`]
    /// answered.
    Ok,
    /// `ERR`: refused. The projector says no more than that; `ERR?` asks
    /// for its last error code, which is a different thing (a fault, not a
    /// refusal).
    Refused,
    /// `PWR=xx`
    Power(PowerStatus),
    /// `SOURCE=xx`. The raw code: what each means depends on the model, see
    /// [`Source`].
    Source(u8),
    /// `LAMP=n`: lamp hours.
    Lamp(u32),
    /// `ERR=xx`: the projector's error code, `00` for none.
    Error(u8),
    /// `MUTE=ON` / `MUTE=OFF`.
    Mute(bool),
    /// A line this crate does not parse, or one that did not parse.
    Other(Line),
}

/// A reply line as received, for [`Reply::Other`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Line {
    buf: [u8; REPLY_MAX],
    len: usize,
}

impl Line {
    fn from_bytes(bytes: &[u8]) -> Self {
        let len = bytes.len().min(REPLY_MAX);
        let mut buf = [0; REPLY_MAX];
        buf[..len].copy_from_slice(&bytes[..len]);
        Line { buf, len }
    }

    /// The line's bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// The line as text, if it is ASCII.
    pub fn as_str(&self) -> Option<&str> {
        core::str::from_utf8(self.as_bytes())
            .ok()
            .filter(|s| s.is_ascii())
    }
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.as_str() {
            Some(s) => write!(f, "{s:?}"),
            None => write!(f, "{:02x?}", self.as_bytes()),
        }
    }
}

impl Reply {
    /// Parses one reply line: the text before the prompt, with terminators
    /// already stripped. An empty line is [`Reply::Ok`].
    pub fn parse(line: &[u8]) -> Reply {
        if line.is_empty() {
            return Reply::Ok;
        }
        if line == b"ERR" {
            return Reply::Refused;
        }
        let parsed = (|| {
            let eq = line.iter().position(|&b| b == b'=')?;
            let (key, value) = (&line[..eq], &line[eq + 1..]);
            Some(match key {
                b"PWR" => Reply::Power(PowerStatus::from_code(hex_u8(value)?)),
                b"SOURCE" => Reply::Source(hex_u8(value)?),
                b"LAMP" => Reply::Lamp(decimal_u32(value)?),
                b"ERR" => Reply::Error(hex_u8(value)?),
                b"MUTE" => match value {
                    b"ON" => Reply::Mute(true),
                    b"OFF" => Reply::Mute(false),
                    _ => return None,
                },
                _ => return None,
            })
        })();
        parsed.unwrap_or(Reply::Other(Line::from_bytes(line)))
    }
}

fn hex_u8(digits: &[u8]) -> Option<u8> {
    if digits.len() != 2 {
        return None;
    }
    let nibble = |d: u8| match d {
        b'0'..=b'9' => Some(d - b'0'),
        b'A'..=b'F' => Some(d - b'A' + 10),
        b'a'..=b'f' => Some(d - b'a' + 10),
        _ => None,
    };
    Some(nibble(digits[0])? << 4 | nibble(digits[1])?)
}

fn decimal_u32(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    digits.iter().try_fold(0u32, |acc, &d| {
        d.is_ascii_digit().then(|| acc * 10 + u32::from(d - b'0'))
    })
}

/// Turns the projector's byte stream into [`Reply`]s.
///
/// Feed it every byte received; it returns a reply each time a prompt
/// completes one. Carriage returns and line feeds end a line; the last
/// non-empty line before the prompt is the reply. NUL bytes, which some
/// models emit around power transitions, are dropped.
#[derive(Clone)]
pub struct Framer {
    line: [u8; REPLY_MAX],
    len: usize,
    /// The last complete non-empty line, waiting for its prompt.
    last: Option<Line>,
}

impl Default for Framer {
    fn default() -> Self {
        Self::new()
    }
}

impl Framer {
    /// A framer with nothing buffered.
    pub const fn new() -> Self {
        Framer {
            line: [0; REPLY_MAX],
            len: 0,
            last: None,
        }
    }

    /// Forgets anything partial: call before sending a command, so a stale
    /// fragment cannot be taken for its reply.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One received byte. `Some` when it was the prompt that completes a
    /// reply.
    pub fn push(&mut self, byte: u8) -> Option<Reply> {
        match byte {
            PROMPT => {
                self.end_line();
                let reply = match self.last.take() {
                    Some(line) => Reply::parse(line.as_bytes()),
                    None => Reply::Ok,
                };
                Some(reply)
            }
            b'\r' | b'\n' => {
                self.end_line();
                None
            }
            0 => None,
            byte => {
                // Past REPLY_MAX the line is cut; see `Reply::Other`.
                if self.len < REPLY_MAX {
                    self.line[self.len] = byte;
                    self.len += 1;
                }
                None
            }
        }
    }

    fn end_line(&mut self) {
        if self.len > 0 {
            let line = Line::from_bytes(&self.line[..self.len]);
            self.last = Some(line);
            self.len = 0;
        }
    }
}

/// The projector's power state, as `PWR?` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerStatus {
    /// `00`: standby, with the network (if any) off.
    StandbyNetworkOff,
    /// `01`: lamp on.
    LampOn,
    /// `02`: warming up.
    Warmup,
    /// `03`: cooling down.
    Cooldown,
    /// `04`: standby, with the network on.
    StandbyNetworkOn,
    /// `05`: standby after an abnormality (a fault: check `ERR?`).
    AbnormalityStandby,
    /// `07`: WirelessHD standby (the 5030UBe/6030UB's WirelessHD models).
    WirelessHdStandby,
    /// Any other code.
    Unknown(u8),
}

impl PowerStatus {
    /// From the two-digit hex code.
    pub fn from_code(code: u8) -> Self {
        match code {
            0x00 => PowerStatus::StandbyNetworkOff,
            0x01 => PowerStatus::LampOn,
            0x02 => PowerStatus::Warmup,
            0x03 => PowerStatus::Cooldown,
            0x04 => PowerStatus::StandbyNetworkOn,
            0x05 => PowerStatus::AbnormalityStandby,
            0x07 => PowerStatus::WirelessHdStandby,
            code => PowerStatus::Unknown(code),
        }
    }

    /// The two-digit hex code.
    pub fn code(self) -> u8 {
        match self {
            PowerStatus::StandbyNetworkOff => 0x00,
            PowerStatus::LampOn => 0x01,
            PowerStatus::Warmup => 0x02,
            PowerStatus::Cooldown => 0x03,
            PowerStatus::StandbyNetworkOn => 0x04,
            PowerStatus::AbnormalityStandby => 0x05,
            PowerStatus::WirelessHdStandby => 0x07,
            PowerStatus::Unknown(code) => code,
        }
    }

    /// Collapsed to on or off: warming up counts as on, cooling down as off.
    /// This is the collapse the HTTP API's `power` field has always made.
    pub fn is_on(self) -> bool {
        matches!(self, PowerStatus::LampOn | PowerStatus::Warmup)
    }

    /// Whether the projector is mid-transition and will refuse power
    /// commands until it is done.
    pub fn is_transitioning(self) -> bool {
        matches!(self, PowerStatus::Warmup | PowerStatus::Cooldown)
    }

    /// The camelCase name the HTTP API has always used.
    ///
    /// These are fixed: Node-RED flows and the basement controller match on
    /// them. `standbyModeNetworkOn` and `unknown` are new; the Linux bridge
    /// failed the whole request on those codes instead.
    pub fn api_name(self) -> &'static str {
        match self {
            PowerStatus::StandbyNetworkOff => "standbyModeNetworkOff",
            PowerStatus::LampOn => "lampOn",
            PowerStatus::Warmup => "warmup",
            PowerStatus::Cooldown => "coolDown",
            PowerStatus::StandbyNetworkOn => "standbyModeNetworkOn",
            PowerStatus::AbnormalityStandby => "abnormalityStandby",
            PowerStatus::WirelessHdStandby => "wirelessHdStandby",
            PowerStatus::Unknown(_) => "unknown",
        }
    }

    /// A short label for people (Home Assistant, the web page).
    pub fn label(self) -> &'static str {
        match self {
            PowerStatus::StandbyNetworkOff | PowerStatus::StandbyNetworkOn => "Standby",
            PowerStatus::LampOn => "On",
            PowerStatus::Warmup => "Warming up",
            PowerStatus::Cooldown => "Cooling down",
            PowerStatus::AbnormalityStandby => "Fault",
            PowerStatus::WirelessHdStandby => "WirelessHD standby",
            PowerStatus::Unknown(_) => "Unknown",
        }
    }
}

/// An input source the 5030UB offers: its `SOURCE` code, the name the HTTP
/// API uses, and a label for people.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    /// The `SOURCE xx` code.
    pub code: u8,
    /// The camelCase name the HTTP API has always used. Fixed: clients
    /// match on it.
    pub api_name: &'static str,
    /// A label for Home Assistant's select and the web page.
    pub label: &'static str,
}

/// The sources the HTTP API has always accepted, in its order.
///
/// The codes and API names are the Linux bridge's; the labels are what each
/// code means on the 5030UB according to Epson's TW9200-family command list
/// (10 Component, 20/21 PC, 30 HDMI1, 31 HDMI1 Digital-RGB, 41 Video, A0
/// HDMI2). `SOURCE?` can report codes not listed here; those are passed
/// through as raw codes. See `docs/epson-esc-vp21.md`.
pub const SOURCES: &[Source] = &[
    Source {
        code: 0x30,
        api_name: "input3Hdmi",
        label: "HDMI1",
    },
    Source {
        code: 0xa0,
        api_name: "hdmi2",
        label: "HDMI2",
    },
    Source {
        code: 0x10,
        api_name: "input1",
        label: "Component",
    },
    Source {
        code: 0x20,
        api_name: "input2DSub15",
        label: "PC",
    },
    Source {
        code: 0x21,
        api_name: "input2Rgb",
        label: "PC (RGB)",
    },
    Source {
        code: 0x31,
        api_name: "input3DigitalRgb",
        label: "HDMI1 (Digital RGB)",
    },
    Source {
        code: 0x40,
        api_name: "video",
        label: "Video",
    },
    Source {
        code: 0x41,
        api_name: "videoRca",
        label: "Video (RCA)",
    },
];

impl Source {
    /// The source with this code.
    pub fn from_code(code: u8) -> Option<Source> {
        SOURCES.iter().copied().find(|s| s.code == code)
    }

    /// The source with this API name.
    pub fn from_api_name(name: &str) -> Option<Source> {
        SOURCES.iter().copied().find(|s| s.api_name == name)
    }

    /// The source with this label.
    pub fn from_label(label: &str) -> Option<Source> {
        SOURCES.iter().copied().find(|s| s.label == label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(framer: &mut Framer, bytes: &[u8]) -> Option<Reply> {
        let mut out = None;
        for &b in bytes {
            if let Some(reply) = framer.push(b) {
                assert!(out.is_none(), "two replies in {bytes:?}");
                out = Some(reply);
            }
        }
        out
    }

    #[test]
    fn encodes_commands() {
        assert_eq!(Command::QueryPower.encode().as_bytes(), b"PWR?\r");
        assert_eq!(Command::PowerOn.encode().as_bytes(), b"PWR ON\r");
        assert_eq!(Command::PowerOff.encode().as_bytes(), b"PWR OFF\r");
        assert_eq!(Command::SetSource(0xa0).encode().as_bytes(), b"SOURCE A0\r");
        assert_eq!(Command::SetSource(0x30).encode().as_bytes(), b"SOURCE 30\r");
        assert_eq!(Command::Wake.encode().as_bytes(), b"\r");
        assert_eq!(Command::SetMute(true).encode().as_bytes(), b"MUTE ON\r");
    }

    #[test]
    fn frames_a_query_reply() {
        let mut f = Framer::new();
        assert_eq!(
            feed(&mut f, b"PWR=01\r:"),
            Some(Reply::Power(PowerStatus::LampOn))
        );
    }

    #[test]
    fn frames_a_bare_prompt() {
        let mut f = Framer::new();
        assert_eq!(feed(&mut f, b":"), Some(Reply::Ok));
    }

    #[test]
    fn frames_a_refusal() {
        let mut f = Framer::new();
        assert_eq!(feed(&mut f, b"ERR\r:"), Some(Reply::Refused));
    }

    #[test]
    fn tolerates_crlf_nul_and_a_leading_prompt() {
        let mut f = Framer::new();
        // A stray prompt from an earlier wake is its own (empty) reply.
        assert_eq!(feed(&mut f, b":"), Some(Reply::Ok));
        assert_eq!(feed(&mut f, b"\0SOURCE=A0\r\n:"), Some(Reply::Source(0xa0)));
    }

    #[test]
    fn parses_values() {
        assert_eq!(Reply::parse(b"LAMP=1234"), Reply::Lamp(1234));
        assert_eq!(Reply::parse(b"ERR=00"), Reply::Error(0));
        assert_eq!(Reply::parse(b"ERR=0A"), Reply::Error(0x0a));
        assert_eq!(Reply::parse(b"MUTE=OFF"), Reply::Mute(false));
        assert_eq!(
            Reply::parse(b"PWR=09"),
            Reply::Power(PowerStatus::Unknown(9))
        );
        assert!(matches!(Reply::parse(b"PWR=1"), Reply::Other(_)));
        assert!(matches!(Reply::parse(b"WHAT"), Reply::Other(_)));
    }

    #[test]
    fn overlong_lines_are_cut_not_panicked_on() {
        let mut f = Framer::new();
        let reply = feed(&mut f, &[b'X'; 100]).or_else(|| f.push(b':'));
        match reply {
            Some(Reply::Other(line)) => assert_eq!(line.as_bytes().len(), REPLY_MAX),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn api_names_are_the_legacy_ones() {
        assert_eq!(
            PowerStatus::from_code(0).api_name(),
            "standbyModeNetworkOff"
        );
        assert_eq!(PowerStatus::from_code(3).api_name(), "coolDown");
        assert_eq!(Source::from_code(0x30).unwrap().api_name, "input3Hdmi");
        assert_eq!(Source::from_api_name("hdmi2").unwrap().code, 0xa0);
        assert!(PowerStatus::Warmup.is_on());
        assert!(!PowerStatus::Cooldown.is_on());
    }
}
