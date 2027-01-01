//! Pure state machine. No hardware transmission implementation in this crate.
use std::time::Duration;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadioState { Disconnected, AwaitingAudio, Receiving, TxUncertain, Transmitting, LockedOut }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault { Timeout, ClientLost, Transport, AudioError }
pub struct Safety {
    pub state: RadioState,
    pub last_fault: Option<Fault>,
    pub receive_only: bool,
    max_tx: Duration,
    keyed_at: Option<Duration>,
    owner: Option<u64>,
    locked: bool,
}
impl Safety {
    pub fn new(receive_only: bool, max_tx: Duration) -> Self {
        Self { state: RadioState::Disconnected, last_fault: None, receive_only, max_tx, keyed_at: None, owner: None, locked: false }
    }
    pub fn max_tx(&self) -> Duration { self.max_tx }
    pub fn connected(&mut self) { if self.keyed_at.is_none() { self.state = RadioState::AwaitingAudio; } }
    pub fn received_audio(&mut self) {
        if self.keyed_at.is_none() && self.state != RadioState::Disconnected {
            self.state = if self.locked { RadioState::LockedOut } else { RadioState::Receiving };
        }
    }
    /// Simulation only: record uncertain PTT before any potential hardware write.
    pub fn request_tx(&mut self, now: Duration, owner: u64) -> bool {
        if self.receive_only || self.locked || self.state != RadioState::Receiving || self.max_tx.is_zero() { return false; }
        self.keyed_at=Some(now); self.owner=Some(owner); self.state=RadioState::TxUncertain; true
    }
    pub fn key_write_completed(&mut self) { if self.state == RadioState::TxUncertain && !self.locked { self.state=RadioState::Transmitting; } }
    pub fn fault(&mut self, fault: Fault) {
        self.last_fault=Some(fault); self.locked=true;
        self.state=if self.keyed_at.is_some() { RadioState::TxUncertain } else { RadioState::LockedOut };
    }
    pub fn watchdog(&mut self, now: Duration, client: Option<u64>) -> Option<Fault> {
        let start=self.keyed_at?;
        let fault=if self.owner != client { Some(Fault::ClientLost) } else if now.saturating_sub(start)>=self.max_tx { Some(Fault::Timeout) } else { None };
        if let Some(f)=fault { self.fault(f); } fault
    }
    /// Serial RX write is not hardware RF-off confirmation. Explicit operator
    /// recovery is modeled separately and requires a new audio observation.
    pub fn rx_write_completed(&mut self) { self.keyed_at=None; self.owner=None; self.state=RadioState::AwaitingAudio; }
    pub fn explicit_recovery(&mut self) -> bool {
        if self.keyed_at.is_some() || self.state != RadioState::LockedOut { return false; }
        self.locked=false; self.state=RadioState::AwaitingAudio; true
    }
    pub fn disconnected(&mut self) {
        if self.keyed_at.is_some() { self.fault(Fault::Transport); }
        else { self.state=RadioState::Disconnected; }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sec(n:u64)->Duration { Duration::from_secs(n) }
    #[test] fn receive_only_never_keys() {
        let mut s=Safety::new(true,sec(150)); s.connected(); s.received_audio();
        assert!(!s.request_tx(sec(1),1)); assert_eq!(s.state,RadioState::Receiving);
    }
    #[test] fn wspr_and_deadline() {
        let mut s=Safety::new(false,sec(150)); s.connected(); s.received_audio();
        assert!(s.request_tx(sec(1),1)); assert!(!s.request_tx(sec(2),1)); s.key_write_completed();
        assert_eq!(s.watchdog(sec(112),Some(1)),None);
        assert_eq!(s.watchdog(sec(151),Some(1)),Some(Fault::Timeout));
        assert_eq!(s.state,RadioState::TxUncertain); assert!(!s.explicit_recovery());
        s.rx_write_completed(); s.received_audio(); assert_eq!(s.state,RadioState::LockedOut);
        assert!(s.explicit_recovery()); s.received_audio(); assert_eq!(s.state,RadioState::Receiving);
    }
    #[test] fn session_replaced() {
        let mut s=Safety::new(false,sec(150)); s.connected(); s.received_audio(); s.request_tx(sec(1),1);
        assert_eq!(s.watchdog(sec(2),Some(2)),Some(Fault::ClientLost));
    }
    #[test] fn uncertain_survives_disconnect() {
        let mut s=Safety::new(false,sec(150)); s.connected(); s.received_audio(); s.request_tx(sec(1),1);
        s.disconnected(); s.connected(); s.received_audio(); assert_eq!(s.state,RadioState::TxUncertain);
    }
}
