// SPDX-License-Identifier: Apache-2.0
use crate::{
    Claim, Device, DeviceCapabilities, DeviceError as Error, DeviceHandle, DeviceId, DeviceInfo,
    DeviceName, DeviceState as State, Owner, Request, ResourceManager, Result,
};

pub struct DeviceEntry<D> {
    info: DeviceInfo,
    requests: &'static [Request],
    state: State,
    driver: Option<D>,
    sequence: u32,
}

struct Slot<D> {
    generation: u32,
    entry: Option<DeviceEntry<D>>,
}

pub struct Registry<D, const N: usize, const R: usize> {
    slots: [Slot<D>; N],
    resources: ResourceManager<R>,
    len: usize,
}

impl<D, const N: usize, const R: usize> Default for Registry<D, N, R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D, const N: usize, const R: usize> Registry<D, N, R> {
    pub const fn new() -> Self {
        assert!(N <= u16::MAX as usize + 1);
        Self {
            slots: [const {
                Slot {
                    generation: 0,
                    entry: None,
                }
            }; N],
            resources: ResourceManager::new(),
            len: 0,
        }
    }

    pub fn reserve_system(&mut self, requests: &[Request]) -> Result<()> {
        self.resources.claim_all(Owner::SYSTEM, requests)
    }

    pub const fn capacity(&self) -> usize {
        N
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn resource_usage(&self) -> (usize, usize) {
        (self.resources.len(), R)
    }

    pub fn register(
        &mut self,
        info: DeviceInfo,
        driver: D,
        requests: &'static [Request],
    ) -> Result<DeviceId> {
        if self.find_by_name(info.name).is_ok() {
            return Err(Error::AlreadyExists);
        }
        let (index, slot) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.entry.is_none() && slot.generation != u32::MAX)
            .ok_or(if self.len == N {
                Error::RegistryFull
            } else {
                Error::CapacityExhausted
            })?;
        slot.generation += 1;
        slot.entry = Some(DeviceEntry {
            info,
            requests,
            state: State::Registered,
            driver: Some(driver),
            sequence: 0,
        });
        self.len += 1;
        Ok(DeviceId {
            slot: index as u16,
            generation: slot.generation,
        })
    }

    pub fn unregister(&mut self, id: DeviceId) -> Result<D> {
        let entry = self.entry(id)?;
        if entry.driver.is_none() {
            return Err(Error::Busy);
        }
        if entry.state != State::Registered {
            return Err(Error::InvalidState);
        }
        self.len -= 1;
        Ok(self.slots[usize::from(id.slot)]
            .entry
            .take()
            .unwrap()
            .driver
            .unwrap())
    }

    pub fn enumerate(&self) -> impl Iterator<Item = (DeviceId, DeviceInfo, State)> + '_ {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            let entry = slot.entry.as_ref()?;
            Some((
                DeviceId {
                    slot: index as u16,
                    generation: slot.generation,
                },
                entry.info,
                entry.state,
            ))
        })
    }

    pub fn find_by_name(&self, name: DeviceName) -> Result<DeviceId> {
        self.enumerate()
            .find(|(_, info, _)| info.name == name)
            .map(|(id, _, _)| id)
            .ok_or(Error::NotFound)
    }

    pub fn find_by_id(&self, id: DeviceId) -> Result<DeviceInfo> {
        Ok(self.entry(id)?.info)
    }

    pub fn get_info(&self, id: DeviceId) -> Result<DeviceInfo> {
        self.find_by_id(id)
    }

    pub fn get_capabilities(&self, id: DeviceId) -> Result<DeviceCapabilities> {
        Ok(self.entry(id)?.info.capabilities)
    }

    pub fn get_state(&self, id: DeviceId) -> Result<State> {
        Ok(self.entry(id)?.state)
    }

    pub fn resources(&self, id: DeviceId) -> Result<impl Iterator<Item = Claim> + '_> {
        self.entry(id)?;
        Ok(self.resources.by_owner(Owner(u32::from(id.slot))))
    }

    fn entry(&self, id: DeviceId) -> Result<&DeviceEntry<D>> {
        self.slots
            .get(usize::from(id.slot))
            .filter(|slot| slot.generation == id.generation)
            .and_then(|slot| slot.entry.as_ref())
            .ok_or(Error::InvalidDevice)
    }

    fn entry_mut(&mut self, id: DeviceId) -> &mut DeviceEntry<D> {
        self.slots[usize::from(id.slot)].entry.as_mut().unwrap()
    }
}

/// Supplies short, exclusive metadata access to the same registry on each call.
/// Implementations may reject disallowed contexts before invoking the closure.
pub trait Access<D, const N: usize, const R: usize> {
    fn with<T>(&self, operation: impl FnOnce(&mut Registry<D, N, R>) -> T) -> Result<T>;
}

pub struct Service<A>(pub A);

#[derive(Clone, Copy)]
enum Operation {
    Init,
    Open,
    Close(u32),
    Deinit,
    Io(u32, DeviceCapabilities),
}

impl Operation {
    fn transition(self, state: State, sequence: u32) -> Result<State> {
        match self {
            Self::Close(token) | Self::Io(token, _)
                if token != sequence || state != State::Opened =>
            {
                Err(Error::InvalidHandle)
            }
            Self::Init if state == State::Registered => Ok(State::Initializing),
            Self::Open if state == State::Registered => Err(Error::NotInitialized),
            Self::Open if state == State::Opened => Err(Error::ResourceBusy),
            Self::Open if state == State::Initialized && sequence == u32::MAX => {
                Err(Error::CapacityExhausted)
            }
            Self::Open if state == State::Initialized => Ok(State::Opening),
            Self::Close(_) => Ok(State::Closing),
            Self::Io(..) => Ok(State::Opened),
            Self::Deinit if state == State::Initialized => Ok(State::Deinitializing),
            _ if state == State::Faulted => Err(Error::Faulted),
            _ => Err(Error::InvalidState),
        }
    }
}

impl<A> Service<A> {
    /// Borrow the display for a complete operation, outside registry metadata access.
    pub fn with_display<D: Device, const N: usize, const R: usize, T>(
        &self,
        handle: DeviceHandle,
        operation: impl FnOnce(&mut dyn crate::display::DisplayDevice) -> Result<T>,
    ) -> Result<T>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::DISPLAY),
            |driver| operation(driver.display().ok_or(Error::Unsupported)?),
        )
        .map(|(value, _)| value)
    }

    /// Borrow the event reader outside registry metadata access.
    pub fn read_touch<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        wait: crate::touch::TouchWait,
    ) -> Result<crate::touch::TouchEvent>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::TOUCH),
            |driver| driver.touch().ok_or(Error::Unsupported)?.read_event(wait),
        )
        .map(|(value, _)| value)
    }

    #[inline(never)]
    fn begin<D, const N: usize, const R: usize>(
        &self,
        id: DeviceId,
        operation: Operation,
    ) -> Result<D>
    where
        A: Access<D, N, R>,
    {
        let owner = Owner(u32::from(id.slot));
        self.0.with(|registry| {
            let entry = registry.entry(id).map_err(|error| match operation {
                Operation::Close(_) | Operation::Io(..) => Error::InvalidHandle,
                _ => error,
            })?;
            if entry.driver.is_none() {
                return Err(Error::Busy);
            }
            let next = operation.transition(entry.state, entry.sequence)?;
            if let Operation::Io(_, capability) = operation
                && !entry.info.capabilities.contains(capability)
            {
                return Err(Error::Unsupported);
            }
            if matches!(operation, Operation::Init) {
                let requests = entry.requests;
                registry.resources.claim_all(owner, requests)?;
            }
            let entry = registry.entry_mut(id);
            entry.state = next;
            Ok(entry.driver.take().unwrap())
        })?
    }

    #[inline(never)]
    fn finish<D, const N: usize, const R: usize>(
        &self,
        id: DeviceId,
        operation: Operation,
        next: State,
        driver: D,
    ) -> Result<u32>
    where
        A: Access<D, N, R>,
    {
        self.0.with(|registry| {
            if next == State::Registered {
                registry.resources.release_all(Owner(u32::from(id.slot)));
            }
            let entry = registry.entry_mut(id);
            entry.driver = Some(driver);
            entry.state = next;
            if matches!(operation, Operation::Open) && next == State::Opened {
                entry.sequence += 1;
            }
            entry.sequence
        })
    }

    fn operate<D: Device, const N: usize, const R: usize, T>(
        &self,
        id: DeviceId,
        operation: Operation,
        callback: impl FnOnce(&mut D) -> Result<T>,
    ) -> Result<(T, u32)>
    where
        A: Access<D, N, R>,
    {
        let mut driver = self.begin(id, operation)?;

        let mut result = callback(&mut driver);
        let next = match operation {
            Operation::Init if result.is_ok() => State::Initialized,
            Operation::Init => match driver.deinit() {
                Ok(()) => State::Registered,
                Err(_) => State::Faulted,
            },
            Operation::Open if result.is_ok() => State::Opened,
            Operation::Open => match driver.close() {
                Ok(()) => State::Initialized,
                Err(_) => State::Faulted,
            },
            Operation::Close(_) if result.is_ok() => State::Initialized,
            Operation::Deinit if result.is_ok() => State::Registered,
            Operation::Io(..) if result.as_ref().err() != Some(&Error::Faulted) => State::Opened,
            _ => State::Faulted,
        };
        if next == State::Faulted {
            result = Err(Error::Faulted);
        }
        let sequence = self.finish(id, operation, next, driver)?;
        result.map(|value| (value, sequence))
    }

    pub fn init<D: Device, const N: usize, const R: usize>(&self, id: DeviceId) -> Result<()>
    where
        A: Access<D, N, R>,
    {
        self.operate(id, Operation::Init, Device::init)
            .map(|(value, _)| value)
    }

    pub fn open<D: Device, const N: usize, const R: usize>(
        &self,
        id: DeviceId,
    ) -> Result<DeviceHandle>
    where
        A: Access<D, N, R>,
    {
        self.operate(id, Operation::Open, Device::open)
            .map(|(_, sequence)| DeviceHandle { id, sequence })
    }

    pub fn close<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
    ) -> Result<()>
    where
        A: Access<D, N, R>,
    {
        self.operate(handle.id, Operation::Close(handle.sequence), Device::close)
            .map(|(value, _)| value)
    }

    pub fn deinit<D: Device, const N: usize, const R: usize>(&self, id: DeviceId) -> Result<()>
    where
        A: Access<D, N, R>,
    {
        self.operate(id, Operation::Deinit, Device::deinit)
            .map(|(value, _)| value)
    }

    pub fn read<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        buffer: &mut [u8],
    ) -> Result<usize>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::CHARACTER),
            |driver| {
                let io = driver.character().ok_or(Error::Unsupported)?;
                if buffer.is_empty() {
                    Ok(0)
                } else {
                    io.read(buffer)
                }
            },
        )
        .map(|(value, _)| value)
    }

    pub fn write<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        buffer: &[u8],
    ) -> Result<usize>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::CHARACTER),
            |driver| {
                let io = driver.character().ok_or(Error::Unsupported)?;
                if buffer.is_empty() {
                    Ok(0)
                } else {
                    io.write(buffer)
                }
            },
        )
        .map(|(value, _)| value)
    }

    pub fn write_str<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        text: &str,
    ) -> Result<usize>
    where
        A: Access<D, N, R>,
    {
        self.write(handle, text.as_bytes())
    }

    pub fn sample<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
    ) -> Result<u16>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::ANALOG_INPUT),
            |driver| driver.analog_input().ok_or(Error::Unsupported)?.sample(),
        )
        .map(|(sample, _)| sample)
    }

    pub fn spi_transfer<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        tx: &[u8],
        rx: &mut [u8],
        deadline: u32,
    ) -> Result<()>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::SPI),
            |driver| {
                driver
                    .spi()
                    .ok_or(Error::Unsupported)?
                    .transfer(tx, rx, deadline)
            },
        )
        .map(|(value, _)| value)
    }

    pub fn i2c_write_read<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        address: u8,
        tx: &[u8],
        rx: &mut [u8],
        deadline: u32,
    ) -> Result<()>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::I2C),
            |driver| {
                driver
                    .i2c()
                    .ok_or(Error::Unsupported)?
                    .write_read(address, tx, rx, deadline)
            },
        )
        .map(|(value, _)| value)
    }

    pub fn set_high<D: Device, const N: usize, const R: usize>(
        &self,
        handle: DeviceHandle,
        high: bool,
    ) -> Result<()>
    where
        A: Access<D, N, R>,
    {
        self.operate(
            handle.id,
            Operation::Io(handle.sequence, DeviceCapabilities::OUTPUT),
            |driver| {
                let output = driver.output().ok_or(Error::Unsupported)?;
                if high {
                    output.set_high()
                } else {
                    output.set_low()
                }
            },
        )
        .map(|(value, _)| value)
    }
}

#[cfg(test)]
mod tests;
