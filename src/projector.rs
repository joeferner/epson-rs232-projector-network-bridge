//! The projector: one serial link, shared by everything that talks to it.
//!
//! [`Serial`] owns the PL2303 and runs ESC/VP21 exchanges over it — one at a
//! time, which the protocol requires. It sits behind an async mutex
//! ([`PORT`]), and three things take turns with it:
//!
//! - [`poll_task`], which keeps [`snapshot`] fresh: `PWR?` every 10 s (every
//!   3 s while warming up or cooling down), the source and picture mute
//!   while on, lamp hours every five minutes, and `ERR?` on a fault. A poll
//!   that finds the port busy is skipped, not queued.
//! - [`command_task`], which carries out what MQTT asks for ([`request`]).
//! - The HTTP API, which calls [`status`], [`set_power`] and [`set_source`]
//!   directly and waits, the way the Linux bridge's routes did.
//!
//! Timeouts and the power sequencing follow `docs/epson-esc-vp21.md` §10.

use core::cell::Cell;
use core::fmt;

use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel as Queue;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Timer as AsyncTimer, with_timeout};
use esc_vp21::{Command, Framer, PowerStatus, Reply};
use rpi_hal::timer::Timer;
use rpi_hal::usb::dwc2::{Channel, TransferError};

use crate::pl2303::{Pl2303, RxBuffer};

/// How long a wake (`\r`) may take to bring a prompt back.
const WAKE_TIMEOUT: Duration = Duration::from_secs(1);
/// Queries and most sets.
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);
/// `SOURCE xx`: 5 s per Epson, plus margin for a source that is slow to sync.
const SOURCE_TIMEOUT: Duration = Duration::from_secs(10);
/// `PWR ON`: the prompt can wait for the lamp to strike, up to three tries.
const POWER_ON_TIMEOUT: Duration = Duration::from_secs(100);
/// `PWR OFF`.
const POWER_OFF_TIMEOUT: Duration = Duration::from_secs(10);
/// Quiet time between one reply and the next command.
const GAP: Duration = Duration::from_millis(100);
/// How often to ask the PL2303 for received bytes while a reply is due.
const READ_POLL: Duration = Duration::from_millis(5);

/// Poll interval while settled.
const POLL: Duration = Duration::from_secs(10);
/// Poll interval while warming up or cooling down.
const POLL_TRANSITION: Duration = Duration::from_secs(3);
/// How often lamp hours are read.
const LAMP_POLL: Duration = Duration::from_secs(5 * 60);
/// How long a power command waits for a warm-up or cool-down to finish
/// before it gives up.
const TRANSITION_WAIT: Duration = Duration::from_secs(180);
/// Attempts at a refused power or source set, re-reading state between.
const SET_ATTEMPTS: usize = 3;
/// Between those attempts.
const SET_RETRY: Duration = Duration::from_secs(3);

/// Why an exchange with the projector failed.
#[derive(Clone, Copy, Debug)]
pub enum Error {
    /// No PL2303 was found at boot.
    Absent,
    /// No prompt within the command's timeout.
    Timeout,
    /// The USB transfer to or from the adapter failed.
    Usb(TransferError),
    /// The projector answered `ERR`.
    Refused,
    /// The projector answered, but not with what the command asks for.
    Unexpected(Reply),
    /// A power or source change was asked for and never took.
    DidNotTake,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Absent => f.write_str("no serial adapter: the PL2303 was not found at boot"),
            Error::Timeout => f.write_str("the projector did not answer in time"),
            Error::Usb(e) => write!(f, "USB transfer to the serial adapter failed: {e:?}"),
            Error::Refused => f.write_str("the projector refused the command (ERR)"),
            Error::Unexpected(reply) => write!(f, "unexpected reply from the projector: {reply:?}"),
            Error::DidNotTake => f.write_str("the projector did not change state"),
        }
    }
}

impl From<TransferError> for Error {
    fn from(e: TransferError) -> Self {
        Error::Usb(e)
    }
}

/// The serial link to the projector.
pub struct Serial {
    port: Pl2303,
    channel: Channel<'static>,
    timer: &'static Timer,
    rx: RxBuffer,
    framer: Framer,
    last_reply: Instant,
}

impl Serial {
    /// Wraps a configured adapter and a USB host channel of its own.
    pub fn new(port: Pl2303, channel: Channel<'static>, timer: &'static Timer) -> Self {
        Serial {
            port,
            channel,
            timer,
            rx: RxBuffer::new(),
            framer: Framer::new(),
            last_reply: Instant::from_ticks(0),
        }
    }

    /// Sends `command` and waits up to `timeout` for the prompt that ends
    /// its reply.
    async fn exchange(&mut self, command: Command, timeout: Duration) -> Result<Reply, Error> {
        AsyncTimer::at(self.last_reply + GAP).await;

        // Anything already waiting is from an exchange that timed out; it
        // must not be taken for this one's reply.
        for _ in 0..8 {
            if self
                .port
                .read(&mut self.channel, self.timer, &mut self.rx)
                .await?
                == 0
            {
                break;
            }
        }
        self.framer.reset();

        let encoded = command.encode();
        self.port
            .write(&mut self.channel, self.timer, encoded.as_bytes())
            .await?;

        let reply = with_timeout(timeout, self.read_reply()).await;
        self.last_reply = Instant::now();
        match reply {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                logln!(
                    "projector: no reply to {encoded:?} in {} s",
                    timeout.as_secs()
                );
                Err(Error::Timeout)
            }
        }
    }

    async fn read_reply(&mut self) -> Result<Reply, Error> {
        loop {
            let n = self
                .port
                .read(&mut self.channel, self.timer, &mut self.rx)
                .await?;
            if n == 0 {
                AsyncTimer::after(READ_POLL).await;
                continue;
            }
            for &byte in &self.rx.0[..n] {
                if let Some(reply) = self.framer.push(byte) {
                    return Ok(reply);
                }
            }
        }
    }

    /// A query: on a timeout, wakes the projector and asks once more.
    async fn query(&mut self, command: Command) -> Result<Reply, Error> {
        match self.exchange(command, QUERY_TIMEOUT).await {
            Err(Error::Timeout) => {
                // Resync. Its own result does not matter; the retry's does.
                let _ = self.exchange(Command::Wake, WAKE_TIMEOUT).await;
                self.exchange(command, QUERY_TIMEOUT).await
            }
            other => other,
        }
        .and_then(|reply| match reply {
            Reply::Refused => Err(Error::Refused),
            reply => Ok(reply),
        })
    }

    async fn power(&mut self) -> Result<PowerStatus, Error> {
        match self.query(Command::QueryPower).await? {
            Reply::Power(status) => Ok(status),
            other => Err(Error::Unexpected(other)),
        }
    }

    async fn source(&mut self) -> Result<u8, Error> {
        match self.query(Command::QuerySource).await? {
            Reply::Source(code) => Ok(code),
            other => Err(Error::Unexpected(other)),
        }
    }

    async fn lamp(&mut self) -> Result<u32, Error> {
        match self.query(Command::QueryLamp).await? {
            Reply::Lamp(hours) => Ok(hours),
            other => Err(Error::Unexpected(other)),
        }
    }

    async fn error_code(&mut self) -> Result<u8, Error> {
        match self.query(Command::QueryError).await? {
            Reply::Error(code) => Ok(code),
            other => Err(Error::Unexpected(other)),
        }
    }

    async fn mute(&mut self) -> Result<bool, Error> {
        match self.query(Command::QueryMute).await? {
            Reply::Mute(on) => Ok(on),
            other => Err(Error::Unexpected(other)),
        }
    }

    /// Polls `PWR?` until the projector is out of warm-up/cool-down.
    async fn settle(&mut self) -> Result<PowerStatus, Error> {
        let deadline = Instant::now() + TRANSITION_WAIT;
        loop {
            let status = self.power().await?;
            update(|s| s.power = Some(status));
            if !status.is_transitioning() || Instant::now() >= deadline {
                return Ok(status);
            }
            AsyncTimer::after(POLL_TRANSITION).await;
        }
    }

    /// Turns the projector on or off, waiting out a transition in the other
    /// direction first, and retrying a refusal.
    async fn set_power(&mut self, on: bool) -> Result<(), Error> {
        for attempt in 1..=SET_ATTEMPTS {
            let status = self.settle().await?;
            if status.is_on() == on {
                return Ok(());
            }
            let (command, timeout) = if on {
                (Command::PowerOn, POWER_ON_TIMEOUT)
            } else {
                (Command::PowerOff, POWER_OFF_TIMEOUT)
            };
            logln!("projector: {command:?} (attempt {attempt})");
            match self.exchange(command, timeout).await {
                // A slow prompt is not a failure: re-read the state.
                Ok(Reply::Ok) | Err(Error::Timeout) => {
                    let status = self.power().await?;
                    update(|s| s.power = Some(status));
                    if status.is_on() == on || status.is_transitioning() {
                        return Ok(());
                    }
                }
                Ok(Reply::Refused) => logln!("projector: {command:?} refused"),
                Ok(other) => return Err(Error::Unexpected(other)),
                Err(e) => return Err(e),
            }
            AsyncTimer::after(SET_RETRY).await;
        }
        Err(Error::DidNotTake)
    }

    /// Selects an input, retrying a refusal; confirmed with `SOURCE?`.
    async fn set_source(&mut self, code: u8) -> Result<(), Error> {
        for attempt in 1..=SET_ATTEMPTS {
            if self.source().await? == code {
                update(|s| s.source = Some(code));
                return Ok(());
            }
            logln!("projector: SOURCE {code:02X} (attempt {attempt})");
            match self
                .exchange(Command::SetSource(code), SOURCE_TIMEOUT)
                .await
            {
                Ok(Reply::Ok | Reply::Refused) | Err(Error::Timeout) => {}
                Ok(other) => return Err(Error::Unexpected(other)),
                Err(e) => return Err(e),
            }
            AsyncTimer::after(SET_RETRY).await;
        }
        Err(Error::DidNotTake)
    }

    async fn set_mute(&mut self, on: bool) -> Result<(), Error> {
        match self.exchange(Command::SetMute(on), QUERY_TIMEOUT).await? {
            Reply::Ok => {
                update(|s| s.mute = Some(on));
                Ok(())
            }
            Reply::Refused => Err(Error::Refused),
            other => Err(Error::Unexpected(other)),
        }
    }

    /// Reads everything [`Snapshot`] holds that the power state allows.
    async fn refresh(&mut self, lamp: bool) -> Result<(), Error> {
        let power = self.power().await?;
        let previous = snapshot().power;
        update(|s| s.power = Some(power));

        if power == PowerStatus::LampOn {
            let source = self.source().await.ok();
            let mute = self.mute().await.ok();
            update(|s| {
                s.source = source;
                s.mute = mute;
            });
        } else {
            update(|s| {
                s.source = None;
                s.mute = None;
            });
        }

        if power == PowerStatus::AbnormalityStandby && previous != Some(power) {
            let code = self.error_code().await.ok();
            if let Some(code) = code {
                logln!("projector: fault, ERR={code:02X}");
            }
            update(|s| s.error_code = code);
        } else if power != PowerStatus::AbnormalityStandby {
            update(|s| s.error_code = None);
        }

        if lamp && let Ok(hours) = self.lamp().await {
            update(|s| s.lamp_hours = Some(hours));
        }
        Ok(())
    }
}

// SAFETY: `Serial` holds a DWC2 host channel and a `Timer`, which are not
// `Sync` because their register blocks are shared, not because of anything
// thread-specific. This board runs one core and one executor, and the only
// path to a `Serial` is through `PORT`'s mutex, so it is never touched from
// two places at once.
unsafe impl Send for Serial {}

/// The serial link, when there is one.
static PORT: Mutex<CriticalSectionRawMutex, Option<Serial>> = Mutex::new(None);

/// Hands the link to [`PORT`]. Called once, from the executor's first poll.
pub fn install(serial: Serial) {
    match PORT.try_lock() {
        Ok(mut port) => *port = Some(serial),
        Err(_) => logln!("projector: port busy at install; serial link unused"),
    }
    update(|s| s.adapter = true);
}

/// Records that there is no serial adapter, so status says why it is empty.
pub fn mark_absent() {
    update(|s| s.adapter = false);
}

/// What is known about the projector, as of [`Snapshot::updated`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot {
    /// Whether a PL2303 was found at boot.
    pub adapter: bool,
    /// Whether the last exchange got an answer.
    pub reachable: bool,
    pub power: Option<PowerStatus>,
    /// Raw `SOURCE` code; `None` unless the lamp is on.
    pub source: Option<u8>,
    pub lamp_hours: Option<u32>,
    /// `ERR?` after a fault (`PWR=05`); `None` otherwise.
    pub error_code: Option<u8>,
    /// Picture mute (A/V mute); `None` unless the lamp is on.
    pub mute: Option<bool>,
    /// When the projector last answered.
    pub updated: Option<Instant>,
    /// Bumped on every change, so a reader can tell cheaply.
    pub generation: u32,
}

static SNAPSHOT: BlockingMutex<CriticalSectionRawMutex, Cell<Snapshot>> =
    BlockingMutex::new(Cell::new(Snapshot {
        adapter: false,
        reachable: false,
        power: None,
        source: None,
        lamp_hours: None,
        error_code: None,
        mute: None,
        updated: None,
        generation: 0,
    }));

/// The latest [`Snapshot`].
pub fn snapshot() -> Snapshot {
    SNAPSHOT.lock(|s| s.get())
}

fn update(f: impl FnOnce(&mut Snapshot)) {
    SNAPSHOT.lock(|cell| {
        let mut s = cell.get();
        let before = (
            s.adapter,
            s.reachable,
            s.power,
            s.source,
            s.lamp_hours,
            s.error_code,
            s.mute,
        );
        f(&mut s);
        let after = (
            s.adapter,
            s.reachable,
            s.power,
            s.source,
            s.lamp_hours,
            s.error_code,
            s.mute,
        );
        if before != after {
            s.generation = s.generation.wrapping_add(1);
        }
        cell.set(s);
    });
}

/// Records the outcome of a whole operation: reachability, and when.
fn record<T>(result: &Result<T, Error>) {
    match result {
        Ok(_) | Err(Error::Refused | Error::DidNotTake | Error::Unexpected(_)) => update(|s| {
            s.reachable = true;
            s.updated = Some(Instant::now());
        }),
        Err(Error::Timeout | Error::Usb(_)) => update(|s| s.reachable = false),
        Err(Error::Absent) => {}
    }
}

/// Runs `f` on the link, waiting for it if it is busy.
async fn with_port<T>(f: impl AsyncFnOnce(&mut Serial) -> Result<T, Error>) -> Result<T, Error> {
    let mut port = PORT.lock().await;
    let Some(serial) = port.as_mut() else {
        return Err(Error::Absent);
    };
    let result = f(serial).await;
    record(&result);
    result
}

/// Live power state and (when on) source, for the HTTP status route.
pub async fn status() -> Result<(PowerStatus, Option<u8>), Error> {
    with_port(async |serial| {
        let power = serial.power().await?;
        update(|s| s.power = Some(power));
        let source = if power.is_on() {
            let code = serial.source().await?;
            update(|s| s.source = Some(code));
            Some(code)
        } else {
            None
        };
        Ok((power, source))
    })
    .await
}

/// Turns the projector on or off. Returns once the projector has started
/// the change (it may still be warming up or cooling down).
pub async fn set_power(on: bool) -> Result<(), Error> {
    with_port(async |serial| serial.set_power(on).await).await
}

/// Selects an input by `SOURCE` code.
pub async fn set_source(code: u8) -> Result<(), Error> {
    with_port(async |serial| serial.set_source(code).await).await
}

/// Picture mute on or off.
pub async fn set_mute(on: bool) -> Result<(), Error> {
    with_port(async |serial| serial.set_mute(on).await).await
}

/// Something MQTT asked for.
#[derive(Clone, Copy, Debug)]
pub enum Request {
    Power(bool),
    Source(u8),
    Mute(bool),
}

static REQUESTS: Queue<CriticalSectionRawMutex, Request, 4> = Queue::new();

/// Queues `request` for [`command_task`]. Dropped (and logged) if four are
/// already waiting: Home Assistant re-sends, a projector cannot keep up.
pub fn request(request: Request) {
    if REQUESTS.try_send(request).is_err() {
        logln!("projector: {request:?} dropped; the queue is full");
    }
}

/// Carries out queued [`Request`]s, one at a time.
#[embassy_executor::task]
pub async fn command_task() -> ! {
    loop {
        let request = REQUESTS.receive().await;
        let result = match request {
            Request::Power(on) => set_power(on).await,
            Request::Source(code) => set_source(code).await,
            Request::Mute(on) => set_mute(on).await,
        };
        if let Err(e) = result {
            logln!("projector: {request:?} failed: {e}");
        }
        // Re-read what changed rather than waiting for the next poll.
        let _ = with_port(async |serial| serial.refresh(false).await).await;
    }
}

/// Keeps [`snapshot`] fresh.
#[embassy_executor::task]
pub async fn poll_task() -> ! {
    let mut lamp_due = Instant::now();
    loop {
        let lamp = Instant::now() >= lamp_due;
        if let Ok(mut port) = PORT.try_lock()
            && let Some(serial) = port.as_mut()
        {
            let result = serial.refresh(lamp).await;
            record(&result);
            match result {
                Ok(()) if lamp => lamp_due = Instant::now() + LAMP_POLL,
                Ok(()) => {}
                Err(e) => logln!("projector: poll failed: {e}"),
            }
        }
        let interval = match snapshot().power {
            Some(status) if status.is_transitioning() => POLL_TRANSITION,
            _ => POLL,
        };
        AsyncTimer::after(interval).await;
    }
}
