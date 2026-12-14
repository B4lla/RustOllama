//! Host-side adapter over node lease, workspace wire gate and credits.
//! No listening sockets, TLS, grant lookup, filesystem effects or background
//! task. Only a trusted future transport/authority adapter may construct it.
use crate::control::{Coordinator, DataLease, Objective};
use ai_ipc::node_wire::{
    self as wire, Binding, Control, Data, FileSlots, Gate, Negotiated, Offer, Role, Transfer,
};
use ai_performance::{
    traffic::{Dispatch, Priority, Ticket, TrafficLimits, TrafficQueue, TrafficStatus},
    transport,
};
use std::{fmt, io::Read};

#[derive(Debug)]
pub enum Error {
    Lease(crate::control::Error),
    Wire(wire::Error),
    Traffic(transport::Error),
    Binding,
    Closed,
    CleanupPending,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Lease(_) => "workspace data lease unavailable",
            Self::Wire(_) => "invalid workspace wire message",
            Self::Traffic(_) => "workspace traffic credit unavailable",
            Self::Binding => "workspace route/session mismatch",
            Self::Closed => "workspace channel closed",
            Self::CleanupPending => "workspace transport cleanup not confirmed",
        })
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
pub struct WorkspaceChannel {
    lease: DataLease,
    channel: wire::Hash,
    gate: Gate,
    limits: Negotiated,
    traffic: TrafficQueue,
    released: bool,
}
impl WorkspaceChannel {
    /// Exact separately approved workspace data lease plus independent
    /// job/project/direction grant digest from host. A digest is NOT a grant;
    /// this lab does not have the authenticated grant lookup adapter.
    pub fn new(
        c: &mut Coordinator,
        lease: DataLease,
        binding: Binding,
        transfer: Transfer,
        limits: Negotiated,
        role: Role,
        traffic: TrafficLimits,
    ) -> Result<Self> {
        if lease.objective != Objective::Workspace
            || lease.session.epoch != binding.epoch
            || lease.generation != binding.generation
        {
            return Err(Error::Binding);
        }
        c.validate_data(lease).map_err(Error::Lease)?;
        let gate = Gate::new(binding, transfer, limits, role).map_err(Error::Wire)?;
        let traffic = TrafficQueue::new(traffic, binding.channel).map_err(Error::Traffic)?;
        c.claim_workspace_channel(lease, binding.channel)
            .map_err(Error::Lease)?;
        Ok(Self {
            lease,
            channel: binding.channel,
            gate,
            limits,
            traffic,
            released: false,
        })
    }
    /// Advance Coordinator::tick with trusted local monotonic time before
    /// every call. Real I/O must have its own deadline and recheck authority
    /// before staging or acting on returned messages.
    fn live(&mut self, c: &Coordinator) -> Result<()> {
        if self.released || self.gate.closed() {
            return Err(Error::Closed);
        }
        if let Err(e) = c.validate_workspace_channel(self.lease, self.channel) {
            self.stop();
            return Err(Error::Lease(e));
        }
        Ok(())
    }
    pub fn stop(&mut self) {
        self.gate.close();
        self.traffic.stop();
    }
    fn wire_result<T>(&mut self, result: wire::Result<T>) -> Result<T> {
        if result.is_err() || self.gate.closed() {
            self.stop();
        }
        result.map_err(Error::Wire)
    }
    pub fn mark_offer_sent(&mut self, c: &Coordinator, offer: &Offer) -> Result<()> {
        self.live(c)?;
        let result = self.gate.mark_offer_sent(offer);
        self.wire_result(result)
    }
    pub fn attach_file_slots(&mut self, c: &Coordinator, files: &[FileSlots]) -> Result<()> {
        self.live(c)?;
        let result = self.gate.attach_file_slots(files);
        self.wire_result(result)
    }
    pub fn accept_control(&mut self, c: &Coordinator, msg: &Control) -> Result<()> {
        self.live(c)?;
        let result = self.gate.accept_control(msg);
        self.wire_result(result)
    }
    pub fn accept_data(&mut self, c: &Coordinator, msg: &Data) -> Result<()> {
        self.live(c)?;
        let result = self.gate.accept_data(msg);
        self.wire_result(result)
    }
    /// Control and data readers are separate, preselected by host, never by
    /// untrusted frame type. Only bounded decoding here; host provides I/O
    /// deadlines and an authenticated stream. EOF poisons the channel.
    pub fn receive_control(&mut self, c: &Coordinator, reader: &mut impl Read) -> Result<Control> {
        self.live(c)?;
        let result =
            wire::read_control(reader, self.limits).and_then(|v| v.ok_or(wire::Error::Closed));
        let msg = self.wire_result(result)?;
        self.accept_control(c, &msg)?;
        Ok(msg)
    }
    pub fn receive_data(&mut self, c: &Coordinator, reader: &mut impl Read) -> Result<Data> {
        self.live(c)?;
        let result =
            wire::read_data(reader, self.limits).and_then(|v| v.ok_or(wire::Error::Closed));
        let msg = self.wire_result(result)?;
        self.accept_data(c, &msg)?;
        Ok(msg)
    }
    /// Outbound buffer credit only, before allocation. The caller charges
    /// all actual capacity (payload, framing, copies), not just wire bytes.
    /// This workspace lease cannot queue inference or unrelated results.
    pub fn reserve(
        &mut self,
        c: &Coordinator,
        priority: Priority,
        charged_bytes: u64,
    ) -> Result<Ticket> {
        self.live(c)?;
        if !matches!(priority, Priority::Control | Priority::Workspace) {
            return Err(Error::Binding);
        }
        self.traffic
            .enqueue(priority, charged_bytes)
            .map_err(Error::Traffic)
    }
    pub fn next_control(&mut self, c: &Coordinator) -> Result<Option<Dispatch>> {
        self.live(c)?;
        Ok(self.traffic.next_control())
    }
    pub fn next_data(&mut self, c: &Coordinator) -> Result<Option<Dispatch>> {
        self.live(c)?;
        Ok(self.traffic.next_data())
    }
    pub fn status(&self) -> TrafficStatus {
        self.traffic.status()
    }
    pub fn release_buffer(&mut self, ticket: Ticket, cleanup_confirmed: bool) -> Result<()> {
        self.traffic
            .release(ticket, cleanup_confirmed)
            .map_err(Error::Traffic)
    }
    /// Closing, ACK, timeout and route loss do not release the route lease.
    /// A trusted adapter must first confirm physical transport stop and all
    /// local owned buffers dropped. No actual stop or proof is made here.
    pub fn confirm_cleanup(&mut self, c: &mut Coordinator, transport_stopped: bool) -> Result<()> {
        if self.released {
            return Err(Error::Closed);
        }
        if !transport_stopped || !self.gate.closed() || !self.traffic.drained() {
            return Err(Error::CleanupPending);
        }
        c.confirmed_workspace_channel_stopped(self.lease, self.channel)
            .map_err(Error::Lease)?;
        self.released = true;
        Ok(())
    }
}
