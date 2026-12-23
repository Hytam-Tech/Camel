//! The Wi-Fi networks in range, and joining or leaving one Windows already has a profile for, through the WLAN API. No
//! password is ever asked for, read or stored here: a network without a saved profile is listed but cannot be joined.

use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SERVICE_NOT_ACTIVE, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_AVAILABLE_NETWORK, WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS,
    WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST, WlanCloseHandle, WlanConnect, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory,
    WlanGetAvailableNetworkList, WlanOpenHandle, WlanScan, dot11_BSS_type_any, wlan_connection_mode_profile,
};
use windows::core::{GUID, HSTRING, PCWSTR};

/// ERROR_NDIS_DOT11_POWER_STATE_INVALID: the adapter is there, its radio is off.
const RADIO_OFF: u32 = 0x8034_2002;
/// How long a network gets to connect before the panel says it did not.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub ssid: String,
    /// 0 to 100, as Windows rates it.
    pub signal: u8,
    pub secured: bool,
    pub connected: bool,
    /// The saved profile that joins it; None when Windows has never joined it.
    pub profile: Option<String>,
    adapter: GUID,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    /// Why there is no list, in words for the panel.
    Unavailable(String),
    Ready(Vec<Net>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub status: Status,
    /// The network being joined, until it is connected or given up on.
    pub joining: Option<String>,
    pub error: Option<String>,
}

enum Cmd {
    Join(Net),
    Leave(Net),
}

/// Reads the networks every two seconds for as long as it exists: the panel keeps one while it is open.
pub struct Service {
    shared: Arc<Mutex<Snapshot>>,
    tx: mpsc::Sender<Cmd>,
}

impl Service {
    pub fn spawn() -> Self {
        let shared = Arc::new(Mutex::new(Snapshot { status: Status::Loading, joining: None, error: None }));
        let (tx, rx) = mpsc::channel();
        let state = shared.clone();
        std::thread::spawn(move || {
            let mut joining: Option<(Net, Instant)> = None;
            let mut error = None;
            if let Ok(client) = Client::open() {
                client.scan();
            }
            loop {
                let status = list().map_or_else(|e| Status::Unavailable(explain(e)), Status::Ready);
                if let Some((net, since)) = &joining {
                    let joined = matches!(&status, Status::Ready(nets) if nets.iter().any(|n| n.connected && n.ssid == net.ssid && n.adapter == net.adapter));
                    if joined {
                        joining = None;
                    } else if since.elapsed() > CONNECT_TIMEOUT {
                        error = Some(format!("Could not connect to {}", net.ssid));
                        joining = None;
                    }
                }
                *state.lock().unwrap_or_else(PoisonError::into_inner) =
                    Snapshot { status, joining: joining.as_ref().map(|(n, _)| n.ssid.clone()), error: error.clone() };
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(Cmd::Join(net)) => match join(&net) {
                        Ok(()) => (joining, error) = (Some((net, Instant::now())), None),
                        Err(e) => (joining, error) = (None, Some(explain(e))),
                    },
                    Ok(Cmd::Leave(net)) => {
                        joining = None;
                        error = leave(&net).err().map(explain);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self { shared, tx }
    }

    pub fn state(&self) -> Snapshot {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn join(&self, net: Net) {
        let _ = self.tx.send(Cmd::Join(net));
    }

    pub fn leave(&self, net: Net) {
        let _ = self.tx.send(Cmd::Leave(net));
    }
}

/// Signal bars, 0 to 3, for Windows' 0 to 100.
pub fn bars(signal: u8) -> u8 {
    match signal {
        0..=20 => 0,
        21..=45 => 1,
        46..=70 => 2,
        _ => 3,
    }
}

fn explain(code: u32) -> String {
    match code {
        c if c == ERROR_ACCESS_DENIED.0 => "Windows only lists networks when Location access is on for desktop apps".to_owned(),
        c if c == ERROR_SERVICE_NOT_ACTIVE.0 => "The Windows Wi-Fi service is not running".to_owned(),
        RADIO_OFF => "Wi-Fi is off".to_owned(),
        c => format!("Windows returned error {c}"),
    }
}

/// A network's name is chosen by whoever runs it, so control characters and direction overrides are dropped from it.
fn ssid_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.chars().filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')).collect()
}

/// Windows lists a network once per profile and once more without one. Joined here into one row each, connected first,
/// then the strongest.
fn tidy(all: Vec<Net>) -> Vec<Net> {
    let mut out: Vec<Net> = Vec::new();
    for n in all.into_iter().filter(|n| !n.ssid.trim().is_empty()) {
        match out.iter_mut().find(|o| o.ssid == n.ssid && o.adapter == n.adapter && o.secured == n.secured) {
            Some(o) => {
                // the profile in use wins over another one for the same name
                if n.connected || o.profile.is_none() {
                    o.profile = n.profile.or(o.profile.take());
                }
                o.connected |= n.connected;
                o.signal = o.signal.max(n.signal);
            }
            None => out.push(n),
        }
    }
    out.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)).then_with(|| a.ssid.cmp(&b.ssid)));
    out
}

/// A session with the WLAN service, closed when dropped.
struct Client(HANDLE);

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: the handle came from WlanOpenHandle and is closed only here.
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

/// A list the WLAN service allocated, freed when dropped.
struct Owned<T>(*mut T);

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a WLAN call that hands its memory over, and is freed only here.
        unsafe { WlanFreeMemory(self.0.cast()) };
    }
}

fn check(code: u32) -> Result<(), u32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

impl Client {
    fn open() -> Result<Self, u32> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: both out-pointers are live locals; 2 is the client version since Vista.
        check(unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) })?;
        Ok(Self(handle))
    }

    fn adapters(&self) -> Result<Vec<GUID>, u32> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: the handle is open, and `list` is a live out-pointer that is only read after success.
        check(unsafe { WlanEnumInterfaces(self.0, None, &mut list) })?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let list = Owned(list);
        // SAFETY: on success Windows filled `dwNumberOfItems` entries from `InterfaceInfo` on, alive until `list` drops.
        // The pointer is taken from the allocation, not from a `[_; 1]` reference, so it may reach past the first entry.
        let items = unsafe {
            let first = (&raw const (*list.0).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            std::slice::from_raw_parts(first, (*list.0).dwNumberOfItems as usize)
        };
        Ok(items.iter().map(|i| i.InterfaceGuid).collect())
    }

    fn scan(&self) {
        for adapter in self.adapters().unwrap_or_default() {
            // SAFETY: the handle is open and `adapter` outlives the call; the optional arguments are all absent.
            unsafe { WlanScan(self.0, &adapter, None, None, None) };
        }
    }

    fn networks(&self, adapter: GUID) -> Result<Vec<Net>, u32> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: the handle is open, `adapter` and the out-pointer are live locals.
        check(unsafe { WlanGetAvailableNetworkList(self.0, &adapter, 0, None, &mut list) })?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let list = Owned(list);
        // SAFETY: as in `adapters`: `dwNumberOfItems` entries from `Network` on, alive until `list` drops.
        let items = unsafe {
            let first = (&raw const (*list.0).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            std::slice::from_raw_parts(first, (*list.0).dwNumberOfItems as usize)
        };
        Ok(items.iter().map(|n| net(n, adapter)).collect())
    }
}

fn net(n: &WLAN_AVAILABLE_NETWORK, adapter: GUID) -> Net {
    let len = (n.dot11Ssid.uSSIDLength as usize).min(n.dot11Ssid.ucSSID.len());
    let end = n.strProfileName.iter().position(|c| *c == 0).unwrap_or(n.strProfileName.len());
    let saved = n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 && end > 0;
    Net {
        ssid: ssid_text(&n.dot11Ssid.ucSSID[..len]),
        signal: n.wlanSignalQuality.min(100) as u8,
        secured: n.bSecurityEnabled.as_bool(),
        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        profile: saved.then(|| String::from_utf16_lossy(&n.strProfileName[..end])),
        adapter,
    }
}

fn list() -> Result<Vec<Net>, u32> {
    let client = Client::open()?;
    let (mut nets, mut failed) = (Vec::new(), None);
    for adapter in client.adapters()? {
        match client.networks(adapter) {
            Ok(n) => nets.extend(n),
            Err(e) => failed = Some(e),
        }
    }
    // one adapter that is off does not hide what another one sees
    match failed {
        Some(e) if nets.is_empty() => Err(e),
        _ => Ok(tidy(nets)),
    }
}

fn join(net: &Net) -> Result<(), u32> {
    let Some(profile) = &net.profile else { return Ok(()) };
    let client = Client::open()?;
    let profile = HSTRING::from(profile.as_str());
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(profile.as_ptr()),
        dot11BssType: dot11_BSS_type_any,
        ..Default::default()
    };
    // SAFETY: the handle is open; `params` and the profile name it points to outlive the call, and its null pointers
    // mean "any" for a connection by profile.
    check(unsafe { WlanConnect(client.0, &net.adapter, &params, None) })
}

fn leave(net: &Net) -> Result<(), u32> {
    let client = Client::open()?;
    // SAFETY: the handle is open and the adapter's id outlives the call.
    check(unsafe { WlanDisconnect(client.0, &net.adapter, None) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(ssid: &str, signal: u8, connected: bool, profile: Option<&str>) -> Net {
        Net { ssid: ssid.into(), signal, secured: true, connected, profile: profile.map(str::to_owned), adapter: GUID::zeroed() }
    }

    #[test]
    fn signal_maps_to_four_steps() {
        assert_eq!([0, 20, 21, 45, 46, 70, 71, 100].map(bars), [0, 0, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn a_network_is_one_row_with_its_profile_connected_first() {
        let nets = tidy(vec![a("Cafe", 90, false, None), a("Home", 60, true, Some("Home")), a("Home", 65, false, None), a("  ", 99, false, None)]);
        assert_eq!(nets, vec![a("Home", 65, true, Some("Home")), a("Cafe", 90, false, None)]);
        let nets = tidy(vec![a("Home", 60, false, Some("Old")), a("Home", 60, true, Some("Home 2"))]);
        assert_eq!(nets[0].profile.as_deref(), Some("Home 2"), "the profile in use is the one kept");
    }

    #[test]
    fn a_network_record_is_read_within_its_bounds() {
        let mut raw = WLAN_AVAILABLE_NETWORK { wlanSignalQuality: 900, dwFlags: WLAN_AVAILABLE_NETWORK_HAS_PROFILE, ..Default::default() };
        raw.dot11Ssid.uSSIDLength = 4000;
        raw.dot11Ssid.ucSSID = [b'x'; 32];
        raw.strProfileName = [u16::from(b'p'); 256];
        let n = net(&raw, GUID::zeroed());
        assert_eq!((n.ssid.len(), n.signal, n.profile.map(|p| p.len())), (32, 100, Some(256)));
        assert_eq!(ssid_text("a\u{202E}b\nc".as_bytes()), "abc");
    }

    /// Depends on the PC: only proves the calls are wired. Prints no network name.
    #[test]
    fn the_wlan_service_answers() {
        println!("{:?}", list().map(|n| n.len()).map_err(explain));
    }
}
