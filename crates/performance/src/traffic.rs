//! D152/D157/F23 traffic scheduling and credit accounting. Caller charges
//! actual owned buffer capacity including copies; no socket, allocator, QoS
//! reservation, preemption, rate measurement or network throughput claim.
use crate::transport::{CreditWindow, Error};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Control,
    Interactive,
    Results,
    Workspace,
    Preload,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticket {
    scope: [u8; 32],
    control: bool,
    number: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dispatch {
    pub ticket: Ticket,
    pub priority: Priority,
    pub charged_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficLimits {
    pub control_bytes: u64,
    pub control_items: usize,
    pub control_item_bytes: u64,
    pub data_bytes: u64,
    pub data_items: usize,
    pub data_item_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficStatus {
    pub control_bytes: u64,
    pub data_bytes: u64,
    pub queued: usize,
    pub active: usize,
    pub stopped: bool,
}
#[derive(Debug, Clone, Copy)]
struct Entry {
    dispatch: Dispatch,
    active: bool,
}
/// Separate control and bulk credit windows; one dispatched item in each
/// lane at a time. Bulk priority is strict, FIFO within class; no starvation
/// guarantee or interruption of an already-dispatched physical frame.
pub struct TrafficQueue {
    scope: [u8; 32],
    control: CreditWindow,
    data: CreditWindow,
    entries: BTreeMap<Ticket, Entry>,
    stopped: bool,
    control_active: Option<Ticket>,
    data_active: Option<Ticket>,
}
impl TrafficQueue {
    /// Scope must be a fresh host-generated identity for this queue.
    pub fn new(l: TrafficLimits, scope: [u8; 32]) -> Result<Self, Error> {
        if scope == [0; 32] {
            return Err(Error::Invalid);
        }
        // Bound bookkeeping separately from the caller's payload budget.
        if l.control_items > 1024 || l.data_items > 65536 {
            return Err(Error::Invalid);
        }
        l.control_bytes
            .checked_add(l.data_bytes)
            .ok_or(Error::Invalid)?;
        Ok(Self {
            scope,
            control: CreditWindow::new(l.control_bytes, l.control_items, l.control_item_bytes)?,
            data: CreditWindow::new(l.data_bytes, l.data_items, l.data_item_bytes)?,
            entries: BTreeMap::new(),
            stopped: false,
            control_active: None,
            data_active: None,
        })
    }
    pub fn enqueue(&mut self, priority: Priority, charged_bytes: u64) -> Result<Ticket, Error> {
        if self.stopped {
            return Err(Error::Busy);
        }
        let control = priority == Priority::Control;
        let number = if control {
            self.control.reserve(charged_bytes)?
        } else {
            self.data.reserve(charged_bytes)?
        };
        let ticket = Ticket {
            scope: self.scope,
            control,
            number,
        };
        self.entries.insert(
            ticket,
            Entry {
                dispatch: Dispatch {
                    ticket,
                    priority,
                    charged_bytes,
                },
                active: false,
            },
        );
        Ok(ticket)
    }
    /// Service the control stream independently even while data is in flight.
    pub fn next_control(&mut self) -> Option<Dispatch> {
        self.next_lane(true)
    }
    /// Never pick new bulk while a control item is queued and not dispatched.
    /// Once the independent control writer holds it, data can proceed.
    pub fn next_data(&mut self) -> Option<Dispatch> {
        if self
            .entries
            .values()
            .any(|e| e.dispatch.priority == Priority::Control && !e.active)
        {
            return None;
        }
        self.next_lane(false)
    }
    fn next_lane(&mut self, control: bool) -> Option<Dispatch> {
        if self.stopped
            || (if control {
                self.control_active.is_some()
            } else {
                self.data_active.is_some()
            })
        {
            return None;
        }
        let ticket = self
            .entries
            .iter()
            .filter(|(t, e)| t.control == control && !e.active)
            .min_by_key(|(t, e)| (e.dispatch.priority, t.number))
            .map(|(t, _)| *t)?;
        let e = self.entries.get_mut(&ticket)?;
        e.active = true;
        if control {
            self.control_active = Some(ticket);
        } else {
            self.data_active = Some(ticket);
        }
        Some(e.dispatch)
    }
    /// Only local cleanup releases credit; a remote ACK, elapsed timeout or
    /// canceled request alone is not confirmation that buffers were dropped.
    /// Queued entries may also be removed after the caller drops their buffers.
    pub fn release(&mut self, ticket: Ticket, cleanup_confirmed: bool) -> Result<(), Error> {
        if !self.entries.contains_key(&ticket) {
            return Err(Error::UnknownTicket);
        }
        if ticket.control {
            self.control.release(ticket.number, cleanup_confirmed)?;
        } else {
            self.data.release(ticket.number, cleanup_confirmed)?;
        }
        self.entries.remove(&ticket);
        if self.control_active == Some(ticket) {
            self.control_active = None;
        }
        if self.data_active == Some(ticket) {
            self.data_active = None;
        }
        Ok(())
    }
    /// Freeze both lanes; retained credits cannot be reused after a route
    /// loss until the owner confirms every individual allocation was freed.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.control.stop();
        self.data.stop();
    }
    pub fn status(&self) -> TrafficStatus {
        let active = self.control_active.is_some() as usize + self.data_active.is_some() as usize;
        TrafficStatus {
            control_bytes: self.control.used_bytes(),
            data_bytes: self.data.used_bytes(),
            queued: self.entries.len() - active,
            active,
            stopped: self.stopped,
        }
    }
    pub fn drained(&self) -> bool {
        self.entries.is_empty() && self.control.drained() && self.data.drained()
    }
}
