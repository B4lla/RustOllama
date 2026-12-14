//! Pure single-runtime lifecycle. Commands are intents, not authorization or OS effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub generation: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Starting(Lease),
    Running(Lease),
    Stopping(u64),
    Uncertain(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Clock,
    Busy,
    Stale,
    Expired,
    InvalidState,
}

pub struct Supervisor {
    state: State,
    last_generation: u64,
    now: u64,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self {
            state: State::Idle,
            last_generation: 0,
            now: 0,
        }
    }
}

impl Supervisor {
    pub fn state(&self) -> State {
        self.state
    }

    /// Returns the generation requiring stop, including when a start is in flight.
    pub fn tick(&mut self, now: u64) -> Result<Option<u64>, Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if let State::Starting(lease) | State::Running(lease) = self.state {
            if now >= lease.expires_at {
                self.state = State::Stopping(lease.generation);
                return Ok(Some(lease.generation));
            }
        }
        Ok(None)
    }

    pub fn start(&mut self, lease: Lease) -> Result<(), Error> {
        if self.state != State::Idle {
            return Err(Error::Busy);
        }
        if lease.generation <= self.last_generation {
            return Err(Error::Stale);
        }
        if lease.expires_at <= self.now {
            return Err(Error::Expired);
        }
        self.last_generation = lease.generation;
        self.state = State::Starting(lease);
        Ok(())
    }

    pub fn started(&mut self, generation: u64) -> Result<(), Error> {
        match self.state {
            State::Starting(lease) if lease.generation == generation => {
                self.state = State::Running(lease);
                Ok(())
            }
            _ => Err(Error::InvalidState),
        }
    }

    pub fn renew(&mut self, lease: Lease) -> Result<(), Error> {
        let (old, starting) = match self.state {
            State::Starting(old) => (old, true),
            State::Running(old) => (old, false),
            _ => return Err(Error::InvalidState),
        };
        if lease.generation != old.generation {
            return Err(Error::Stale);
        }
        if lease.expires_at <= old.expires_at || lease.expires_at <= self.now {
            return Err(Error::Expired);
        }
        self.state = if starting {
            State::Starting(lease)
        } else {
            State::Running(lease)
        };
        Ok(())
    }

    pub fn stop(&mut self, generation: u64) -> Result<(), Error> {
        match self.state {
            State::Starting(lease) | State::Running(lease) if lease.generation == generation => {
                self.state = State::Stopping(generation);
                Ok(())
            }
            State::Stopping(id) if id == generation => Ok(()),
            _ => Err(Error::InvalidState),
        }
    }

    /// Lost process observation: block new starts until trusted host reconciliation.
    pub fn lost(&mut self, generation: u64) -> Result<(), Error> {
        match self.state {
            State::Starting(lease) | State::Running(lease) if lease.generation == generation => {}
            State::Stopping(id) | State::Uncertain(id) if id == generation => {}
            _ => return Err(Error::InvalidState),
        }
        self.state = State::Uncertain(generation);
        Ok(())
    }

    /// Host must prove no process or pending launch remains. Never infer from timeout.
    pub fn confirmed_absent(&mut self, generation: u64) -> Result<(), Error> {
        match self.state {
            State::Stopping(id) | State::Uncertain(id) if id == generation => {
                self.state = State::Idle;
                Ok(())
            }
            _ => Err(Error::InvalidState),
        }
    }
}
