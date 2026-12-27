//! Remote control: reaching Casterm from a phone or another computer's browser, which gets what is in [`crate::web`].
//!
//! It is off until the user turns it on, and then on until they turn it off, also when the daemon starts again. The
//! connection itself is not encrypted, so it goes over Tailscale as soon as this computer is in that network. On its own
//! it never opens anywhere else than there, or at the address where the user turned it on.

use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Child, Command};

use anyhow::{Context, Result};
use casterm_proto::{Event, Over, Remote, paths};
use qrcode::{Color, QrCode};
use serde_json::{Value, json};

use crate::core::Core;
use crate::network::{self, Address};
use crate::pty;
use crate::web::{self, Serving};

const PORT: u16 = 7717;

/// Where remote control listens, for as long as this is there: without it, the page and every connection end.
pub(crate) struct Listening {
    /// It hears nobody while this computer does not have its address, and everyone again once that is back.
    listener: TcpListener,
    over: Over,
    address: SocketAddr,
    key: String,
    serving: Serving,
    awake: Option<Awake>,
}

impl Listening {
    /// Keeps the socket open for the daemon that takes over, and says whether the user gave its address.
    pub fn hand_over(&mut self) -> io::Result<(RawFd, bool)> {
        // It would go on beside the one of the next daemon, which knows nothing of it.
        self.awake = None;
        Ok((pty::hand_over(self.listener.as_raw_fd())?, self.over == Over::Given))
    }

    fn url(&self, addresses: &[Address]) -> String {
        // Nobody can go to every address there is.
        let own = || network::tailscale(addresses).or_else(|| network::local(addresses));
        let ip = if self.address.ip().is_unspecified() { own() } else { None };
        let address = SocketAddr::new(ip.unwrap_or(self.address.ip()), self.address.port());
        format!("http://{address}/#{}", self.key)
    }
}

impl Core {
    /// Whether other devices can reach Casterm, and how.
    pub(crate) fn remote(&self) -> Value {
        let addresses = network::addresses();
        let tailscale = network::tailscale(&addresses).is_some();
        let Some(remote) = self.state.remote else {
            return json!({ "on": false, "tailscale": tailscale, "text": "Remote control is off." });
        };
        let works = match remote.over {
            Over::Tailscale => "Works from anywhere, encrypted.",
            Over::Network => "Works in this network only, and is not encrypted: others in it may listen.",
            Over::Given => "Works wherever that address is reached, and is not encrypted itself.",
        };
        let mut answer = json!({ "on": true, "over": remote.over, "works": works, "tailscale": tailscale });
        match self.remote.as_ref().filter(|listening| has(&addresses, listening.address.ip())) {
            Some(listening) => {
                let url = listening.url(&addresses);
                answer["code"] = json!(code_of(&url));
                answer["url"] = json!(url);
                answer["devices"] = json!(listening.serving.devices());
            }
            None => {
                answer["text"] = json!(match remote.over {
                    Over::Tailscale => "Remote control waits until Tailscale is connected on this Mac.",
                    _ => "Remote control is on, but this Mac is no longer in the network it was turned on in.",
                });
            }
        }
        answer
    }

    /// Turns it on, or takes it elsewhere when it is on.
    pub(crate) fn remote_on(&mut self, bind: Option<String>, tailscale: bool, new_code: bool) -> Result<Value> {
        let addresses = network::addresses();
        // Who only wants another code has said nothing against the way it goes, also where that is not there just now.
        let stays = self.state.remote.filter(|_| new_code && bind.is_none() && !tailscale);
        let waits = tailscale || stays.is_some();
        let bind = bind.or_else(|| self.config.remote.bind.clone()).filter(|_| !tailscale);
        let at = |ip| Some(SocketAddr::new(ip, PORT));
        let mut remote = match (stays, bind, network::tailscale(&addresses)) {
            (Some(stays), ..) => stays,
            (_, Some(bind), _) => Remote { over: Over::Given, address: Some(read_address(&bind)?) },
            (_, None, Some(ip)) => Remote { over: Over::Tailscale, address: at(ip) },
            // Where it was in Tailscale's network it is again, and no phone needs a new code then.
            (_, None, None) if tailscale => {
                let before = self.state.remote.filter(|remote| remote.over == Over::Tailscale);
                before.unwrap_or(Remote { over: Over::Tailscale, address: None })
            }
            (_, None, None) => {
                let ip = network::local(&addresses).context("this Mac is in no network")?;
                Remote { over: Over::Network, address: at(ip) }
            }
        };
        if new_code {
            let _ = std::fs::remove_file(key_file());
        }
        // An address that is not there is an error, but for one that is waited for.
        match remote.address.filter(|address| !waits || has(&addresses, address.ip())) {
            Some(address) => remote.address = Some(self.listen_at(address, remote.over, new_code)?),
            None => self.remote = None,
        }
        self.state.remote = Some(remote);
        self.changed();
        Ok(self.remote())
    }

    pub(crate) fn remote_off(&mut self) {
        (self.remote, self.state.remote) = (None, None);
        self.changed();
    }

    /// Goes on with remote control as it was before this daemon: with the socket that was kept open for it, where there
    /// is one.
    pub(crate) fn resume_remote(&mut self, kept: Option<(RawFd, bool)>) {
        if let Some((descriptor, given)) = kept
            && let Err(error) = self.take_over_remote(descriptor, given)
        {
            eprintln!("remote control does not go on: {error:#}");
        }
        self.follow_network();
    }

    fn take_over_remote(&mut self, descriptor: RawFd, given: bool) -> Result<()> {
        let listener = TcpListener::from(pty::inherited(descriptor)?);
        let address = listener.local_addr()?;
        // An older version says no more of it than this.
        let remote = self.state.remote.get_or_insert_with(|| {
            let over = match address.ip() {
                _ if given => Over::Given,
                ip if network::is_tailscales(ip) => Over::Tailscale,
                _ => Over::Network,
            };
            Remote { over, address: Some(address) }
        });
        let over = remote.over;
        self.remote = Some(self.listen(listener, over)?);
        Ok(())
    }

    /// Goes where this computer went: over Tailscale from when it is connected on, and otherwise to where remote control
    /// was as soon as that is there again.
    pub(crate) fn follow_network(&mut self) {
        let Some(remote) = self.state.remote else { return };
        let addresses = network::addresses();
        let moves = moves_to(remote, network::tailscale(&addresses));
        let Some(address) = moves.or(remote.address).filter(|address| has(&addresses, address.ip())) else { return };
        let over = if moves.is_some() { Over::Tailscale } else { remote.over };
        if let Err(error) = self.listen_at(address, over, false) {
            eprintln!("remote control does not go on: {error:#}");
        } else if moves.is_some() {
            self.state.remote = Some(Remote { over, address: Some(address) });
            self.changed();
            self.tell(&Event::RemoteMoved);
        }
    }

    /// Listens at an address, unless it does already and need not begin anew, and says which it is: the system chooses the
    /// port where there is none.
    fn listen_at(&mut self, address: SocketAddr, over: Over, anew: bool) -> Result<SocketAddr> {
        let listener = match self.remote.take_if(|listening| listening.address == address) {
            Some(same) if same.over == over && !anew => {
                self.remote = Some(same);
                return Ok(address);
            }
            // Nobody else can listen there beside it.
            Some(same) => same.listener,
            None => TcpListener::bind(address).with_context(|| format!("cannot listen on {address}"))?,
        };
        let listening = self.listen(listener, over)?;
        let address = listening.address;
        self.remote = Some(listening);
        Ok(address)
    }

    fn listen(&self, listener: TcpListener, over: Over) -> Result<Listening> {
        let (address, key) = (listener.local_addr()?, key()?);
        listener.set_nonblocking(true)?;
        let _in_runtime = self.runtime.enter();
        let door = tokio::net::TcpListener::from_std(listener.try_clone()?)?;
        let serving = web::serve(door, over, &key, self.messages.clone())?;
        Ok(Listening { listener, over, address, key, serving, awake: Awake::start() })
    }
}

/// Where remote control goes on its own: to Tailscale's address, unless it is there or the user gave another one.
fn moves_to(remote: Remote, tailscale: Option<IpAddr>) -> Option<SocketAddr> {
    let address = SocketAddr::new(tailscale?, PORT);
    (remote.over != Over::Given && remote.address != Some(address)).then_some(address)
}

fn has(addresses: &[Address], ip: IpAddr) -> bool {
    ip.is_unspecified() || addresses.iter().any(|address| address.ip == ip)
}

/// A code of the link to point a phone at, as rows of dark and light.
fn code_of(url: &str) -> Vec<String> {
    let Ok(code) = QrCode::new(url) else { return Vec::new() };
    let row = |row: &[Color]| row.iter().map(|color| if *color == Color::Dark { '1' } else { '0' }).collect();
    code.to_colors().chunks(code.width()).map(row).collect()
}

/// An address as the user gives it, with its port or without.
fn read_address(bind: &str) -> Result<SocketAddr> {
    let address = bind.parse().or_else(|_| bind.parse::<IpAddr>().map(|ip| (ip, PORT).into()));
    address.with_context(|| format!("{bind} is no address"))
}

fn key_file() -> std::path::PathBuf {
    paths::home().join("remote-key")
}

/// The key every link holds, made the first time and kept, so a phone stays paired.
fn key() -> Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    if let Ok(key) = std::fs::read_to_string(key_file())
        && key.len() == 64
    {
        return Ok(key);
    }
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut options = std::fs::OpenOptions::new();
    std::io::Write::write_all(
        &mut options.write(true).create(true).truncate(true).mode(0o600).open(key_file())?,
        key.as_bytes(),
    )?;
    Ok(key)
}

/// Keeps this computer awake for as long as it is there, but only on its charger: nobody reaches one that sleeps, and
/// nobody expects an empty battery.
struct Awake(Child);

impl Awake {
    fn start() -> Option<Self> {
        // It also ends with this process, should that not get to end it.
        let own = std::process::id().to_string();
        Command::new("/usr/bin/caffeinate").args(["-s", "-w", &own]).spawn().ok().map(Self)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_to_tailscale_on_its_own_and_nowhere_else() {
        let ip = |ip: &str| Some(ip.parse::<IpAddr>().unwrap());
        let on = |over, address: &str| Remote { over, address: Some(read_address(address).unwrap()) };
        let tailscale = "100.101.102.103";
        let there = Some(read_address(tailscale).unwrap());

        assert_eq!(moves_to(on(Over::Network, "192.168.1.5"), ip(tailscale)), there);
        assert_eq!(moves_to(on(Over::Network, "192.168.1.5"), None), None);
        assert_eq!(moves_to(Remote { over: Over::Tailscale, address: None }, ip(tailscale)), there, "it waited for it");
        assert_eq!(moves_to(on(Over::Tailscale, tailscale), ip(tailscale)), None);
        assert_eq!(moves_to(on(Over::Tailscale, "100.64.0.1"), ip(tailscale)), there, "another account's network");
        assert_eq!(moves_to(on(Over::Given, "192.168.1.5"), ip(tailscale)), None);
    }

    #[test]
    fn an_address_may_come_without_its_port() {
        assert_eq!(read_address("127.0.0.1").unwrap(), SocketAddr::from(([127, 0, 0, 1], PORT)));
        assert_eq!(read_address("127.0.0.1:80").unwrap().port(), 80);
        assert_eq!(read_address("::1").unwrap().port(), PORT);
        assert!(read_address("my-mac").is_err());
    }
}
