// SPDX-License-Identifier: Apache-2.0
use super::*;
use crate::{CharacterDevice, DeviceClass, I2cBus, Resource, SpiBus};
use core::cell::{Cell, RefCell};

const PIN: Request = Request::exclusive(Resource::Gpio { port: 0, pin: 13 });
const DMA: Request = Request::exclusive(Resource::Dma(1));
const CLAIMS: &[Request] = &[DMA];
const COLLISION: &[Request] = &[DMA, PIN];

#[derive(Default)]
struct Mock<'a> {
    init: Option<Error>,
    cleanup: Option<Error>,
    io: Option<Error>,
    hook: Option<&'a dyn Fn()>,
}

impl Device for Mock<'_> {
    fn init(&mut self) -> Result<()> {
        self.init.map_or(Ok(()), Err)
    }

    fn deinit(&mut self) -> Result<()> {
        self.cleanup.map_or(Ok(()), Err)
    }

    fn character(&mut self) -> Option<&mut dyn CharacterDevice> {
        Some(self)
    }
}

impl CharacterDevice for Mock<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        if let Some(hook) = self.hook {
            hook();
        }
        if let Some(error) = self.io {
            return Err(error);
        }
        buffer[0] = 7;
        Ok(1)
    }

    fn write(&mut self, _: &[u8]) -> Result<usize> {
        self.io.map_or(Ok(1), Err)
    }
}

struct Local<D, const N: usize, const R: usize>(RefCell<Registry<D, N, R>>);

impl<D, const N: usize, const R: usize> Access<D, N, R> for Local<D, N, R> {
    fn with<T>(&self, f: impl FnOnce(&mut Registry<D, N, R>) -> T) -> Result<T> {
        Ok(f(&mut self.0.borrow_mut()))
    }
}

fn info(name: &str) -> DeviceInfo {
    DeviceInfo {
        name: DeviceName::new(name).unwrap(),
        class: DeviceClass::Character,
        capabilities: DeviceCapabilities::CHARACTER,
    }
}

#[test]
fn display_and_touch_capabilities_validate_handles_and_restore_loans() {
    use crate::{
        display::{Dimensions, DisplayDevice, Orientation, Rect, Rgb565},
        touch::{TouchDevice, TouchEvent, TouchWait},
    };

    struct Panel;

    impl Device for Panel {
        fn init(&mut self) -> Result<()> {
            Ok(())
        }

        fn deinit(&mut self) -> Result<()> {
            Ok(())
        }

        fn display(&mut self) -> Option<&mut dyn DisplayDevice> {
            Some(self)
        }

        fn touch(&mut self) -> Option<&mut dyn TouchDevice> {
            Some(self)
        }
    }

    impl DisplayDevice for Panel {
        fn dimensions(&self) -> Dimensions {
            Dimensions::new(1, 1)
        }

        fn orientation(&self) -> Orientation {
            Orientation::Deg0
        }

        fn set_orientation(&mut self, _: Orientation, _: u32) -> Result<()> {
            Err(Error::Unsupported)
        }

        fn fill_rect(&mut self, _: Rect, _: Rgb565, _: u32) -> Result<()> {
            Err(Error::Timeout)
        }

        fn write_pixels(&mut self, _: Rect, _: &[Rgb565], _: u32) -> Result<()> {
            Err(Error::Unsupported)
        }
    }

    impl TouchDevice for Panel {
        fn read_event(&mut self, wait: TouchWait) -> Result<TouchEvent> {
            assert_eq!(wait, TouchWait::NoWait);
            Err(Error::WouldBlock)
        }
    }

    let model = Service(Local::<Panel, 1, 1>(RefCell::new(Registry::new())));
    let id = model
        .0
        .with(|table| {
            table.register(
                DeviceInfo {
                    name: DeviceName::new("panel").unwrap(),
                    class: DeviceClass::Display,
                    capabilities: DeviceCapabilities::DISPLAY.union(DeviceCapabilities::TOUCH),
                },
                Panel,
                CLAIMS,
            )
        })
        .unwrap()
        .unwrap();
    model.init(id).unwrap();
    let handle = model.open(id).unwrap();
    let fill = model.with_display(handle, |display| {
        // Access can re-enter the registry while the driver is out on loan.
        assert_eq!(
            model.read_touch(handle, TouchWait::NoWait),
            Err(Error::Busy)
        );
        display.clear(Rgb565::BLACK, 100)
    });
    assert_eq!(fill, Err(Error::Timeout));
    assert_eq!(
        model.read_touch(handle, TouchWait::NoWait),
        Err(Error::WouldBlock)
    );
    model.close(handle).unwrap();
    assert_eq!(
        model.with_display(handle, |_| Ok(())),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        model.read_touch(handle, TouchWait::NoWait),
        Err(Error::InvalidHandle)
    );
    model.deinit(id).unwrap();
    assert_eq!(
        model.0.with(|table| table.resource_usage()).unwrap(),
        (0, 1)
    );
}

#[test]
fn bus_loan_returns_after_cancel_and_preserves_claims_when_faulted() {
    struct Bus<'a> {
        hook: &'a dyn Fn(),
        failure: &'a Cell<Option<Error>>,
    }

    impl Device for Bus<'_> {
        fn init(&mut self) -> Result<()> {
            Ok(())
        }
        fn deinit(&mut self) -> Result<()> {
            Ok(())
        }
        fn spi(&mut self) -> Option<&mut dyn SpiBus> {
            Some(self)
        }
        fn i2c(&mut self) -> Option<&mut dyn I2cBus> {
            Some(self)
        }
    }

    impl SpiBus for Bus<'_> {
        fn transfer(&mut self, tx: &[u8], rx: &mut [u8], deadline: u32) -> Result<()> {
            assert_eq!(deadline, 1);
            (self.hook)();
            if let Some(error) = self.failure.get() {
                return Err(error);
            }
            rx.copy_from_slice(tx);
            Ok(())
        }
    }

    impl I2cBus for Bus<'_> {
        fn write_read(
            &mut self,
            address: u8,
            tx: &[u8],
            rx: &mut [u8],
            deadline: u32,
        ) -> Result<()> {
            assert_eq!(address, 0x50);
            self.transfer(tx, rx, deadline)
        }
    }

    let handle = Cell::new(None);
    let failing = Cell::new(Some(Error::Cancelled));
    let nested = Cell::new(None::<&dyn Fn()>);
    let hook = || nested.get().unwrap()();
    let service = Service(Local(RefCell::new(Registry::<Bus<'_>, 2, 1>::new())));
    let reenter = || {
        // This also checks the driver callback is outside the metadata loan.
        assert_eq!(service.close(handle.get().unwrap()), Err(Error::Busy));
    };
    nested.set(Some(&reenter));
    let info = DeviceInfo {
        name: DeviceName::new("bus0").unwrap(),
        class: DeviceClass::Bus,
        capabilities: DeviceCapabilities::SPI.union(DeviceCapabilities::I2C),
    };
    let id = service
        .0
        .with(|r| {
            r.register(
                info,
                Bus {
                    hook: &hook,
                    failure: &failing,
                },
                CLAIMS,
            )
        })
        .unwrap()
        .unwrap();
    service.init(id).unwrap();
    let token = service.open(id).unwrap();
    handle.set(Some(token));
    let mut data = [0xa5];
    assert_eq!(
        service.spi_transfer(token, &[7], &mut data, 1),
        Err(Error::Cancelled)
    );
    assert_eq!(data, [0xa5]);
    failing.set(None);
    assert_eq!(
        service.i2c_write_read(token, 0x50, &[7], &mut data, 1),
        Ok(())
    );
    assert_eq!(data, [7]);
    failing.set(Some(Error::Faulted));
    assert_eq!(
        service.spi_transfer(token, &[9], &mut data, 1),
        Err(Error::Faulted)
    );
    assert_eq!(
        service.spi_transfer(token, &[9], &mut data, 1),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        service.0.with(|r| r.get_state(id)).unwrap(),
        Ok(State::Faulted)
    );
    assert_eq!(service.0.with(|r| r.resource_usage()).unwrap(), (1, 1));
}

#[test]
fn registry_names_slots_and_retirement() {
    let mut table = Registry::<(), 1, 1>::new();
    assert!(table.is_empty());
    assert_eq!(table.capacity(), 1);
    for name in ["", "A", "foo.bar", "茅", "12345678901234567"] {
        assert_eq!(DeviceName::new(name), Err(Error::InvalidArgument));
    }
    let a = info("test_0123456789-");
    assert_eq!(a.name.as_str(), "test_0123456789-");
    assert_eq!(table.find_by_name(a.name), Err(Error::NotFound));
    let old = table.register(a, (), &[]).unwrap();
    assert_eq!(table.register(a, (), &[]), Err(Error::AlreadyExists));
    assert_eq!(table.register(info("b"), (), &[]), Err(Error::RegistryFull));
    assert_eq!(table.enumerate().next(), Some((old, a, State::Registered)));
    assert_eq!(table.find_by_name(a.name), Ok(old));
    assert_eq!(table.find_by_id(old), Ok(a));
    assert_eq!(
        table.get_capabilities(old),
        Ok(DeviceCapabilities::CHARACTER)
    );
    assert_eq!(table.unregister(old), Ok(()));
    assert_eq!(table.unregister(old), Err(Error::InvalidDevice));
    assert_eq!(
        table.get_info(DeviceId {
            slot: 1,
            generation: 1
        }),
        Err(Error::InvalidDevice)
    );
    table.slots[0].generation = u32::MAX - 1;
    let last = table.register(a, (), &[]).unwrap();
    assert_ne!(old, last);
    assert_eq!(table.get_info(old), Err(Error::InvalidDevice));
    assert_eq!(table.unregister(last), Ok(()));
    assert_eq!(table.register(a, (), &[]), Err(Error::CapacityExhausted));
}

#[test]
fn claims_are_transactional_and_canonical() {
    let mut table = ResourceManager::<3>::new();
    let a = Owner::SYSTEM;
    let b = Owner(0);
    assert!(table.is_empty());
    table.claim(a, PIN).unwrap();
    assert_eq!(table.claim(a, PIN), Err(Error::AlreadyExists));
    assert_eq!(table.claim_all(b, COLLISION), Err(Error::ResourceConflict));
    assert_eq!(table.by_owner(b).count(), 0);
    assert_eq!(
        table.release(b, PIN.resource()),
        Err(Error::PermissionDenied)
    );
    assert_eq!(table.release(b, DMA.resource()), Err(Error::NotFound));
    table.claim(b, DMA).unwrap();
    assert_eq!(table.claim(a, DMA), Err(Error::ResourceConflict));
    assert_eq!(table.capacity(), 3);

    for resource in [
        Resource::Interrupt(7),
        Resource::Peripheral(7),
        Resource::Timer(7),
    ] {
        let request = Request::exclusive(resource);
        table.claim(a, request).unwrap();
        assert_eq!(table.claim(b, request), Err(Error::ResourceConflict));
        if resource == Resource::Timer(7) {
            assert_eq!(
                table.claim(
                    b,
                    Request::exclusive(Resource::TimerChannel {
                        timer: 7,
                        channel: 1
                    })
                ),
                Err(Error::ResourceConflict)
            );
        }
        assert_eq!(
            table.claim(b, Request::exclusive(Resource::Dma(2))),
            Err(Error::CapacityExhausted)
        );
        table.release(a, resource).unwrap();
    }

    let gate = Request::shared_gate(1, 7);
    table.release(b, DMA.resource()).unwrap();
    table.claim(a, gate).unwrap();
    assert_eq!(
        table.claim(b, Request::shared_gate(1, 8)),
        Err(Error::ResourceConflict)
    );
    table.claim(b, gate).unwrap();
    assert_eq!(table.references(gate.resource()), 2);
    table.release(a, gate.resource()).unwrap();
    assert_eq!(table.references(gate.resource()), 1);
}

#[test]
fn mmio_ranges_are_half_open_and_checked() {
    let mut table = ResourceManager::<4>::new();
    let mmio = |start, length| Request::exclusive(Resource::Mmio { start, length });
    let a = Owner(0);
    table.claim(a, mmio(10, 10)).unwrap();
    assert_eq!(table.claim(a, mmio(19, 1)), Err(Error::ResourceConflict));
    assert_eq!(table.claim(a, mmio(9, 30)), Err(Error::ResourceConflict));
    table.claim_all(a, &[mmio(0, 10), mmio(20, 10)]).unwrap();
    assert_eq!(table.claim(a, mmio(2, 0)), Err(Error::InvalidArgument));
    assert_eq!(
        table.claim(a, mmio(usize::MAX, 1)),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        table.claim_all(a, &[mmio(30, 10), mmio(35, 1)]),
        Err(Error::ResourceConflict)
    );
    assert_eq!(table.len(), 3);
}

#[test]
fn lifecycle_rollback_fault_and_open_sequence() {
    let service = Service(Local::<_, 3, 4>(RefCell::new(Registry::new())));
    let id = service
        .0
        .with(|t| t.register(info("test"), Mock::default(), CLAIMS))
        .unwrap()
        .unwrap();
    assert_eq!(service.open(id), Err(Error::NotInitialized));
    assert_eq!(service.deinit(id), Err(Error::InvalidState));
    service.init(id).unwrap();
    assert_eq!(service.init(id), Err(Error::InvalidState));
    let handle = service.open(id).unwrap();
    assert_eq!(service.open(id), Err(Error::ResourceBusy));
    assert!(matches!(
        service.0.with(|t| t.unregister(id)),
        Ok(Err(Error::InvalidState))
    ));
    assert_eq!(service.deinit(id), Err(Error::InvalidState));
    service.close(handle).unwrap();
    assert_eq!(service.close(handle), Err(Error::InvalidHandle));
    service
        .0
        .with(|t| t.entry_mut(id).sequence = u32::MAX - 1)
        .unwrap();
    let last = service.open(id).unwrap();
    assert_eq!(service.write(handle, b"!"), Err(Error::InvalidHandle));
    service.close(last).unwrap();
    assert_eq!(service.open(id), Err(Error::CapacityExhausted));
    service.deinit(id).unwrap();
    service.0.with(|t| t.unregister(id)).unwrap().unwrap();
    assert_eq!(service.close(last), Err(Error::InvalidHandle));

    let fail = Mock {
        init: Some(Error::Io),
        ..Mock::default()
    };
    let failed = service
        .0
        .with(|t| t.register(info("failed"), fail, CLAIMS))
        .unwrap()
        .unwrap();
    assert_eq!(service.init(failed), Err(Error::Io));
    service
        .0
        .with(|t| {
            assert_eq!(t.get_state(failed), Ok(State::Registered));
            assert_eq!(t.resources(failed).unwrap().count(), 0);
        })
        .unwrap();
    let fail = Mock {
        init: Some(Error::Io),
        cleanup: Some(Error::Timeout),
        ..Mock::default()
    };
    let fault = service
        .0
        .with(|t| t.register(info("fault"), fail, CLAIMS))
        .unwrap()
        .unwrap();
    assert_eq!(service.init(fault), Err(Error::Faulted));
    assert_eq!(service.init(failed), Err(Error::ResourceConflict));
    service
        .0
        .with(|t| {
            assert_eq!(t.get_state(fault), Ok(State::Faulted));
            assert_eq!(t.resources(fault).unwrap().count(), 1);
            assert!(matches!(t.unregister(fault), Err(Error::InvalidState)));
        })
        .unwrap();
}

#[test]
fn io_loan_rejects_reentrant_close_and_unregister() {
    // Keep the callback target independent of the table's mutable borrow.
    let callback: Cell<Option<&dyn Fn()>> = Cell::new(None);
    let invoke = || callback.get().unwrap()();
    let service = Service(Local::<_, 2, 2>(RefCell::new(Registry::new())));
    let id = service
        .0
        .with(|t| {
            t.register(
                info("test"),
                Mock {
                    hook: Some(&invoke),
                    ..Mock::default()
                },
                &[],
            )
        })
        .unwrap()
        .unwrap();
    service.init(id).unwrap();
    let handle = service.open(id).unwrap();
    let reenter = || {
        assert_eq!(service.close(handle), Err(Error::Busy));
        assert!(matches!(
            service.0.with(|t| t.unregister(id)),
            Ok(Err(Error::Busy))
        ));
    };
    callback.set(Some(&reenter));
    assert_eq!(service.read(handle, &mut []), Ok(0));
    assert_eq!(service.write_str(handle, ""), Ok(0));
    assert_eq!(service.write_str(handle, "abc"), Ok(1));
    assert_eq!(service.set_high(handle, true), Err(Error::Unsupported));
    let mut buffer = [0; 4];
    assert_eq!(service.read(handle, &mut buffer), Ok(1));
    assert_eq!(buffer, [7, 0, 0, 0]);
    callback.set(None);
    for error in [Error::WouldBlock, Error::Timeout, Error::Io] {
        service
            .0
            .with(|t| t.entry_mut(id).driver.as_mut().unwrap().io = Some(error))
            .unwrap();
        assert_eq!(service.write(handle, b"a"), Err(error));
    }
    service.close(handle).unwrap();
}

#[test]
fn seeded_registry_and_resource_reference_model() {
    const DEVICE_COUNT: usize = 4;
    const OWNERS: usize = 3;
    const GATES: usize = 4;
    let service = Service(Local::<_, DEVICE_COUNT, 1>(RefCell::new(Registry::new())));
    let mut resources = ResourceManager::<6>::new();
    let names = ["a", "b", "c", "d"].map(info);
    let mut live = [None; DEVICE_COUNT];
    let mut states = [None; DEVICE_COUNT];
    let mut handles = [None; DEVICE_COUNT];
    let mut expired = [None; DEVICE_COUNT];
    let mut claims = [[false; GATES]; OWNERS];
    let mut seed = 0x0dce_7219_u32;
    for _ in 0..100_000 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let i = ((seed >> 8) as usize) % DEVICE_COUNT;
        let op = seed % 11;
        match op {
            0 => {
                let actual = service
                    .0
                    .with(|t| t.register(names[i], Mock::default(), &[]))
                    .unwrap();
                if live[i].is_some() {
                    assert_eq!(actual, Err(Error::AlreadyExists));
                } else {
                    live[i] = Some(actual.unwrap());
                    states[i] = Some(State::Registered);
                }
            }
            1..=5 => {
                if let Some(id) = live[i] {
                    let state = states[i].unwrap();
                    match op {
                        1 => {
                            let actual = service.init(id);
                            assert_eq!(
                                actual,
                                if state == State::Registered {
                                    Ok(())
                                } else {
                                    Err(Error::InvalidState)
                                }
                            );
                            if actual.is_ok() {
                                states[i] = Some(State::Initialized);
                            }
                        }
                        2 => match state {
                            State::Initialized => {
                                let handle = service.open(id).unwrap();
                                assert_ne!(Some(handle), expired[i]);
                                handles[i] = Some(handle);
                                states[i] = Some(State::Opened);
                            }
                            State::Opened => assert_eq!(service.open(id), Err(Error::ResourceBusy)),
                            _ => assert_eq!(service.open(id), Err(Error::NotInitialized)),
                        },
                        3 => {
                            if let Some(handle) = handles[i].take() {
                                service.close(handle).unwrap();
                                expired[i] = Some(handle);
                                states[i] = Some(State::Initialized);
                            }
                        }
                        4 => {
                            let actual = service.deinit(id);
                            assert_eq!(
                                actual,
                                if state == State::Initialized {
                                    Ok(())
                                } else {
                                    Err(Error::InvalidState)
                                }
                            );
                            if actual.is_ok() {
                                states[i] = Some(State::Registered);
                            }
                        }
                        _ => {
                            let actual = service.0.with(|t| t.unregister(id)).unwrap();
                            if state == State::Registered {
                                assert!(actual.is_ok());
                                live[i] = None;
                                states[i] = None;
                            } else {
                                assert!(matches!(actual, Err(Error::InvalidState)));
                            }
                        }
                    }
                }
            }
            _ => {
                let who = ((seed >> 16) as usize) % OWNERS;
                let next = (i + 1) % GATES;
                let owner = Owner(who as u32);
                let gate = |j: usize| Request::shared_gate(j as u16, 1);
                let total = claims.iter().flatten().filter(|&&set| set).count();
                if op == 6 {
                    let expected = if claims[who][i] {
                        Ok(())
                    } else if claims.iter().any(|row| row[i]) {
                        Err(Error::PermissionDenied)
                    } else {
                        Err(Error::NotFound)
                    };
                    assert_eq!(resources.release(owner, gate(i).resource()), expected);
                    claims[who][i] = false;
                } else if op == 7 {
                    let expected = if claims.iter().any(|row| row[i]) {
                        Err(Error::ResourceConflict)
                    } else if total == 6 {
                        Err(Error::CapacityExhausted)
                    } else {
                        Ok(())
                    };
                    let exclusive = Request::exclusive(gate(i).resource());
                    assert_eq!(resources.claim(Owner::SYSTEM, exclusive), expected);
                    if expected.is_ok() {
                        resources
                            .release(Owner::SYSTEM, gate(i).resource())
                            .unwrap();
                    }
                } else {
                    let pair = op == 8;
                    let expected = if claims[who][i] || (pair && claims[who][next]) {
                        Err(Error::AlreadyExists)
                    } else if total + 1 + usize::from(pair) > 6 {
                        Err(Error::CapacityExhausted)
                    } else {
                        Ok(())
                    };
                    let requests = [gate(i), gate(next)];
                    assert_eq!(
                        resources.claim_all(owner, &requests[..1 + usize::from(pair)]),
                        expected
                    );
                    if expected.is_ok() {
                        claims[who][i] = true;
                        if pair {
                            claims[who][next] = true;
                        }
                    }
                }
            }
        }
        service
            .0
            .with(|table| {
                assert_eq!(table.len(), live.iter().flatten().count());
                assert_eq!(table.enumerate().count(), table.len());
                for (index, name) in names.iter().enumerate() {
                    assert_eq!(table.find_by_name(name.name).ok(), live[index]);
                    if let Some(id) = live[index] {
                        assert_eq!(table.get_state(id).ok(), states[index]);
                    }
                }
            })
            .unwrap();
        for handle in expired.into_iter().flatten() {
            assert_eq!(service.write(handle, b"!"), Err(Error::InvalidHandle));
        }
        for handle in handles.into_iter().flatten() {
            assert_eq!(service.write(handle, b"!"), Ok(1));
        }
        assert_eq!(
            resources.len(),
            claims.iter().flatten().filter(|&&set| set).count()
        );
        for (who, row) in claims.iter().enumerate() {
            let actual = resources.by_owner(Owner(who as u32));
            assert_eq!(actual.count(), row.iter().filter(|&&set| set).count());
            for (gate, &held) in row.iter().enumerate() {
                let actual = resources
                    .by_owner(Owner(who as u32))
                    .any(|claim| claim.request.resource() == Resource::ClockGate(gate as u16));
                assert_eq!(actual, held);
                assert_eq!(
                    resources.references(Resource::ClockGate(gate as u16)),
                    claims.iter().filter(|r| r[gate]).count()
                );
            }
        }
    }
}
