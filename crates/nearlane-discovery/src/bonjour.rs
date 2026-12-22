//! DNS-SD through the system's Bonjour service, which keeps the only list of nearby services. iOS
//! lets apps use multicast directly only with a special permission from Apple.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::net::Ipv4Addr;
use std::os::fd::AsRawFd;
use std::ptr;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use tracing::warn;

use crate::{Advertisement, Event, Problem, SERVICE_TYPE, Sighting};

/// An operation in progress, or the connection that carries them (`DNSServiceRef`).
type Operation = *mut c_void;

const SHARE_CONNECTION: u32 = 0x4000;
const ADD: u32 = 0x2;
const IPV4: u32 = 0x1;
/// `kDNSServiceErr_PolicyDenied`
const NOT_PERMITTED: i32 = -65570;

type BrowseReply = extern "C" fn(Operation, u32, u32, i32, *const c_char, *const c_char, *const c_char, *mut c_void);
type RegisterReply = extern "C" fn(Operation, u32, i32, *const c_char, *const c_char, *const c_char, *mut c_void);
type ResolveReply =
    extern "C" fn(Operation, u32, u32, i32, *const c_char, *const c_char, u16, u16, *const u8, *mut c_void);
type AddressReply = extern "C" fn(Operation, u32, u32, i32, *const c_char, *const libc::sockaddr, u32, *mut c_void);

#[rustfmt::skip]
unsafe extern "C" {
    fn DNSServiceCreateConnection(op: *mut Operation) -> i32;
    fn DNSServiceRefSockFD(op: Operation) -> c_int;
    fn DNSServiceProcessResult(op: Operation) -> i32;
    fn DNSServiceRefDeallocate(op: Operation);
    fn DNSServiceRegister(
        op: *mut Operation, flags: u32, interface: u32, name: *const c_char, kind: *const c_char,
        domain: *const c_char, host: *const c_char, port_be: u16, txt_len: u16, txt: *const u8,
        reply: RegisterReply, context: *mut c_void,
    ) -> i32;
    fn DNSServiceBrowse(
        op: *mut Operation, flags: u32, interface: u32, kind: *const c_char, domain: *const c_char,
        reply: BrowseReply, context: *mut c_void,
    ) -> i32;
    fn DNSServiceResolve(
        op: *mut Operation, flags: u32, interface: u32, name: *const c_char, kind: *const c_char,
        domain: *const c_char, reply: ResolveReply, context: *mut c_void,
    ) -> i32;
    fn DNSServiceGetAddrInfo(
        op: *mut Operation, flags: u32, interface: u32, protocols: u32, host: *const c_char,
        reply: AddressReply, context: *mut c_void,
    ) -> i32;
}

pub(crate) struct Backend {
    commands: Sender<Option<Advertisement>>,
    wake: Mutex<PipeWriter>,
}

impl Backend {
    pub fn start(events: UnboundedSender<Event>) -> io::Result<Self> {
        let (commands, received) = mpsc::channel();
        let (woken, wake) = io::pipe()?;
        thread::Builder::new().name("bonjour".into()).spawn(move || run(&received, woken, &events))?;
        Ok(Self { commands, wake: Mutex::new(wake) })
    }

    pub fn advertise(&self, advertisement: Option<Advertisement>) {
        let _ = self.commands.send(advertisement);
        let _ = self.wake.lock().write_all(&[0]);
    }
}

/// Runs until the backend is dropped. The system cuts the connection when it suspends the app, so
/// a lost connection is replaced.
fn run(commands: &Receiver<Option<Advertisement>>, mut woken: PipeReader, events: &UnboundedSender<Event>) {
    let mut advertisement = None;
    loop {
        match Session::open(events).and_then(|mut session| session.run(commands, &mut woken, &mut advertisement)) {
            Ok(()) => return,
            Err(code) => {
                warn!("Bonjour stopped with error {code}; restarting");
                let problem = match code {
                    NOT_PERMITTED => Problem::NotPermitted,
                    _ => Problem::Failed(format!("Bonjour error {code}")),
                };
                let _ = events.send(Event::Works(Err(problem)));
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// What the system reported. Its callbacks only record this, and the session acts on it later,
/// because an operation must not be cancelled from inside its own callback.
enum Reply {
    Found { name: CString, interface: u32, added: bool },
    Resolved { op: Operation, host: CString, interface: u32, port: u16, txt: HashMap<String, String> },
    Address { op: Operation, ip: Ipv4Addr, added: bool },
    Failed(i32),
}

type Replies = RefCell<Vec<Reply>>;

/// One service on one interface.
struct Service {
    resolve: Operation,
    lookup: Option<(CString, Operation)>,
    sighting: Sighting,
}

struct Session<'a> {
    connection: Operation,
    replies: Box<Replies>,
    registration: Option<Operation>,
    services: HashMap<(CString, u32), Service>,
    events: &'a UnboundedSender<Event>,
}

fn check(code: i32) -> Result<(), i32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

impl<'a> Session<'a> {
    fn open(events: &'a UnboundedSender<Event>) -> Result<Self, i32> {
        let mut connection = ptr::null_mut();
        // SAFETY: the out-pointer is valid; `Drop` releases the connection once.
        check(unsafe { DNSServiceCreateConnection(&mut connection) })?;
        let session =
            Self { connection, replies: Box::default(), registration: None, services: HashMap::new(), events };
        session.begin(|op, context| {
            let kind = service_type();
            // SAFETY: the strings outlive the call, which copies them.
            unsafe { DNSServiceBrowse(op, SHARE_CONNECTION, 0, kind.as_ptr(), ptr::null(), on_browse, context) }
        })?;
        Ok(session)
    }

    /// Start an operation on the shared connection. Its context is `self.replies`, which stays in
    /// place and outlives the connection.
    fn begin(&self, start: impl FnOnce(*mut Operation, *mut c_void) -> i32) -> Result<Operation, i32> {
        let mut op = self.connection;
        check(start(&mut op, ptr::from_ref::<Replies>(&self.replies).cast_mut().cast()))?;
        Ok(op)
    }

    fn run(
        &mut self,
        commands: &Receiver<Option<Advertisement>>,
        woken: &mut PipeReader,
        advertisement: &mut Option<Advertisement>,
    ) -> Result<(), i32> {
        self.register(advertisement.as_ref())?;
        // The system refuses at once or not at all, but says nothing if all is well.
        let mut patience = 2000;
        loop {
            // SAFETY: the connection is open, and `fds` is valid for its length.
            let mut fds = [unsafe { DNSServiceRefSockFD(self.connection) }, woken.as_raw_fd()].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, patience) } == 0 {
                let _ = self.events.send(Event::Works(Ok(())));
                patience = -1;
            }
            if fds[1].revents != 0 {
                let _ = woken.read(&mut [0; 64]);
                loop {
                    match commands.try_recv() {
                        Ok(new) => *advertisement = new,
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return Ok(()),
                    }
                }
                self.register(advertisement.as_ref())?;
            }
            if fds[0].revents != 0 {
                // SAFETY: the connection is open; callbacks touch only `self.replies`.
                check(unsafe { DNSServiceProcessResult(self.connection) })?;
                for reply in self.replies.take() {
                    self.handle(reply)?;
                }
            }
        }
    }

    fn register(&mut self, advertisement: Option<&Advertisement>) -> Result<(), i32> {
        if let Some(old) = self.registration.take() {
            // SAFETY: `old` is live and no longer used.
            unsafe { DNSServiceRefDeallocate(old) };
        }
        let Some(ad) = advertisement else { return Ok(()) };
        let mut txt = Vec::new();
        for (key, value) in &ad.txt {
            txt.push((key.len() + 1 + value.len()) as u8);
            txt.extend_from_slice(format!("{key}={value}").as_bytes());
        }
        let (name, kind) = (CString::new(&*ad.label).expect("labels have no NUL"), service_type());
        let registration = self.begin(|op, context| {
            let (len, port) = (txt.len() as u16, ad.port.to_be());
            // SAFETY: the strings and `txt` outlive the call, which copies them.
            unsafe {
                DNSServiceRegister(
                    op,
                    SHARE_CONNECTION,
                    0,
                    name.as_ptr(),
                    kind.as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    port,
                    len,
                    txt.as_ptr(),
                    on_register,
                    context,
                )
            }
        })?;
        self.registration = Some(registration);
        Ok(())
    }

    fn handle(&mut self, reply: Reply) -> Result<(), i32> {
        match reply {
            Reply::Failed(code) => return Err(code),
            Reply::Found { name, interface, added: true } => {
                let (kind, domain) = (service_type(), c"local.");
                let resolve = self.begin(|op, context| {
                    // SAFETY: the strings outlive the call, which copies them.
                    unsafe {
                        DNSServiceResolve(
                            op,
                            SHARE_CONNECTION,
                            interface,
                            name.as_ptr(),
                            kind.as_ptr(),
                            domain.as_ptr(),
                            on_resolve,
                            context,
                        )
                    }
                })?;
                let sighting = Sighting { port: 0, txt: HashMap::new(), addresses: BTreeSet::new() };
                if let Some(old) = self.services.insert((name, interface), Service { resolve, lookup: None, sighting })
                {
                    old.cancel();
                }
            }
            Reply::Found { name, interface, added: false } => {
                if let Some(service) = self.services.remove(&(name.clone(), interface)) {
                    service.cancel();
                    self.report(&name);
                }
            }
            Reply::Resolved { op, host, interface, port, txt } => {
                let Some(name) = self.find(|service| service.resolve == op) else { return Ok(()) };
                let same_host = |service: &Service| service.lookup.as_ref().is_some_and(|(known, _)| *known == host);
                if !self.services.get(&name).is_some_and(same_host) {
                    let lookup = self.begin(|op, context| {
                        // SAFETY: the host name outlives the call, which copies it.
                        unsafe {
                            DNSServiceGetAddrInfo(
                                op,
                                SHARE_CONNECTION,
                                interface,
                                IPV4,
                                host.as_ptr(),
                                on_address,
                                context,
                            )
                        }
                    })?;
                    let service = self.services.get_mut(&name).expect("just found");
                    service.sighting.addresses.clear();
                    if let Some((_, old)) = service.lookup.replace((host, lookup)) {
                        // SAFETY: `old` is live and no longer used.
                        unsafe { DNSServiceRefDeallocate(old) };
                    }
                }
                let service = self.services.get_mut(&name).expect("just found");
                (service.sighting.port, service.sighting.txt) = (port, txt);
                self.report(&name.0);
            }
            Reply::Address { op, ip, added } => {
                let Some(name) = self.find(|service| service.lookup.as_ref().is_some_and(|(_, lookup)| *lookup == op))
                else {
                    return Ok(());
                };
                let addresses = &mut self.services.get_mut(&name).expect("just found").sighting.addresses;
                if if added { addresses.insert(ip) } else { addresses.remove(&ip) } {
                    self.report(&name.0);
                }
            }
        }
        Ok(())
    }

    fn find(&self, wanted: impl Fn(&Service) -> bool) -> Option<(CString, u32)> {
        self.services.iter().find(|(_, service)| wanted(service)).map(|(name, _)| name.clone())
    }

    /// Tell the receiver what is known about a service, over all interfaces.
    fn report(&self, name: &CStr) {
        let mut seen = self.services.iter().filter(|((n, _), _)| **n == *name).map(|(_, service)| &service.sighting);
        let label = name.to_string_lossy().into_owned();
        let Some(first) = seen.next() else {
            let _ = self.events.send(Event::Gone(label));
            return;
        };
        let mut all = first.clone();
        for sighting in seen {
            all.addresses.extend(&sighting.addresses);
            if all.txt.is_empty() {
                (all.port, all.txt) = (sighting.port, sighting.txt.clone());
            }
        }
        if !all.txt.is_empty() && !all.addresses.is_empty() {
            let _ = self.events.send(Event::Seen(label, all));
        }
    }
}

impl Service {
    fn cancel(self) {
        for op in [Some(self.resolve), self.lookup.map(|(_, lookup)| lookup)].into_iter().flatten() {
            // SAFETY: the operation is live and no longer used.
            unsafe { DNSServiceRefDeallocate(op) };
        }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // The next session starts from nothing and would never report that these left.
        for (name, _) in self.services.keys() {
            let _ = self.events.send(Event::Gone(name.to_string_lossy().into_owned()));
        }
        // SAFETY: this also ends every operation that shares the connection.
        unsafe { DNSServiceRefDeallocate(self.connection) };
    }
}

fn service_type() -> CString {
    CString::new(SERVICE_TYPE).expect("no NUL")
}

/// Record a reply.
///
/// # Safety
/// `context` must be the one passed by [`Session::begin`], on the session's thread.
unsafe fn record(context: *mut c_void, reply: Reply) {
    // SAFETY: the session owns the list and outlives its operations.
    unsafe { &*context.cast::<Replies>() }.borrow_mut().push(reply);
}

extern "C" fn on_browse(
    _: Operation,
    flags: u32,
    interface: u32,
    error: i32,
    name: *const c_char,
    _: *const c_char,
    _: *const c_char,
    context: *mut c_void,
) {
    // SAFETY: the system passes our own context and, on success, valid strings.
    unsafe {
        let reply = match error {
            0 => Reply::Found { name: CStr::from_ptr(name).to_owned(), interface, added: flags & ADD != 0 },
            code => Reply::Failed(code),
        };
        record(context, reply);
    }
}

extern "C" fn on_register(
    _: Operation,
    _: u32,
    error: i32,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
    context: *mut c_void,
) {
    if error != 0 {
        // SAFETY: the system passes our own context.
        unsafe { record(context, Reply::Failed(error)) }
    }
}

extern "C" fn on_resolve(
    op: Operation,
    _: u32,
    interface: u32,
    error: i32,
    _: *const c_char,
    host: *const c_char,
    port_be: u16,
    txt_len: u16,
    txt: *const u8,
    context: *mut c_void,
) {
    if error == 0 {
        // SAFETY: the system passes a valid string, `txt_len` valid bytes and our own context.
        unsafe {
            let txt = if txt_len == 0 { &[] } else { std::slice::from_raw_parts(txt, txt_len.into()) };
            let (host, port) = (CStr::from_ptr(host).to_owned(), u16::from_be(port_be));
            record(context, Reply::Resolved { op, host, interface, port, txt: parse_txt(txt) });
        }
    }
}

extern "C" fn on_address(
    op: Operation,
    flags: u32,
    _: u32,
    error: i32,
    _: *const c_char,
    address: *const libc::sockaddr,
    _: u32,
    context: *mut c_void,
) {
    // SAFETY: on success the system passes a valid address of the stated family, and our context.
    unsafe {
        if error == 0 && i32::from((*address).sa_family) == libc::AF_INET {
            let ip = Ipv4Addr::from(u32::from_be((*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr));
            record(context, Reply::Address { op, ip, added: flags & ADD != 0 });
        }
    }
}

fn parse_txt(mut txt: &[u8]) -> HashMap<String, String> {
    let mut entries = HashMap::new();
    while let Some((len, rest)) = txt.split_first() {
        let Some((entry, rest)) = rest.split_at_checked((*len).into()) else { break };
        if let Some((key, value)) = String::from_utf8_lossy(entry).split_once('=') {
            entries.insert(key.to_owned(), value.to_owned());
        }
        txt = rest;
    }
    entries
}
