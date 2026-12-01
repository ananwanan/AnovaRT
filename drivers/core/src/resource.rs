// SPDX-License-Identifier: Apache-2.0
use crate::{DeviceError as Error, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resource {
    Gpio { port: u8, pin: u8 },
    Peripheral(u16),
    Interrupt(u16),
    Dma(u16),
    Mmio { start: usize, length: usize },
    ClockGate(u16),
    AdcPrescaler,
    ExtiLine(u8),
    Timer(u16),
    TimerChannel { timer: u16, channel: u8 },
}

impl Resource {
    fn end(self) -> Result<usize> {
        match self {
            Self::Mmio { start, length } if length != 0 => {
                start.checked_add(length).ok_or(Error::InvalidArgument)
            }
            Self::Mmio { .. } => Err(Error::InvalidArgument),
            _ => Ok(0),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Mmio { start: a, .. }, Self::Mmio { start: b, .. }) => {
                a < other.end().unwrap() && b < self.end().unwrap()
            }
            (Self::Timer(a), Self::TimerChannel { timer: b, .. })
            | (Self::TimerChannel { timer: b, .. }, Self::Timer(a)) => a == b,
            _ => self == other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Owner(pub u32);

impl Owner {
    pub const SYSTEM: Self = Self(u32::MAX);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    resource: Resource,
    share: Option<u16>,
}

impl Request {
    pub const fn exclusive(resource: Resource) -> Self {
        Self {
            resource,
            share: None,
        }
    }

    /// Board-defined policy ID. All holders must agree to keep the gate
    /// enabled and preserve its upstream configuration for the claim lifetime.
    pub const fn shared_gate(gate: u16, policy: u16) -> Self {
        Self {
            resource: Resource::ClockGate(gate),
            share: Some(policy),
        }
    }

    pub const fn resource(self) -> Resource {
        self.resource
    }

    fn compatible(self, other: Self) -> bool {
        self.share.is_some() && self == other
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Claim {
    pub owner: Owner,
    pub request: Request,
}

pub struct ResourceManager<const N: usize> {
    claims: [Option<Claim>; N],
    len: usize,
}

impl<const N: usize> Default for ResourceManager<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ResourceManager<N> {
    pub const fn new() -> Self {
        Self {
            claims: [None; N],
            len: 0,
        }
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

    pub fn by_owner(&self, owner: Owner) -> impl Iterator<Item = Claim> + '_ {
        self.claims
            .iter()
            .flatten()
            .copied()
            .filter(move |claim| claim.owner == owner)
    }

    pub fn references(&self, resource: Resource) -> usize {
        self.claims
            .iter()
            .flatten()
            .filter(|claim| claim.request.resource == resource)
            .count()
    }

    pub fn claim(&mut self, owner: Owner, request: Request) -> Result<()> {
        self.claim_all(owner, &[request])
    }

    pub fn claim_all(&mut self, owner: Owner, requests: &[Request]) -> Result<()> {
        if requests.len() > N {
            return Err(Error::CapacityExhausted);
        }
        for (i, &request) in requests.iter().enumerate() {
            request.resource.end()?;
            for prior in &requests[..i] {
                if request.resource == prior.resource {
                    return Err(Error::AlreadyExists);
                }
                if request.resource.overlaps(prior.resource) {
                    return Err(Error::ResourceConflict);
                }
            }
            for claim in self.claims.iter().flatten() {
                if request.resource.overlaps(claim.request.resource) {
                    if owner == claim.owner && request.resource == claim.request.resource {
                        return Err(Error::AlreadyExists);
                    }
                    if !request.compatible(claim.request) {
                        return Err(Error::ResourceConflict);
                    }
                }
            }
        }
        if requests.len() > N - self.len {
            return Err(Error::CapacityExhausted);
        }
        for (slot, &request) in self.claims.iter_mut().filter(|s| s.is_none()).zip(requests) {
            *slot = Some(Claim { owner, request });
        }
        self.len += requests.len();
        Ok(())
    }

    pub fn release(&mut self, owner: Owner, resource: Resource) -> Result<()> {
        let mut found = false;
        for slot in &mut self.claims {
            if let Some(claim) = slot
                && claim.request.resource == resource
            {
                if claim.owner == owner {
                    *slot = None;
                    self.len -= 1;
                    return Ok(());
                }
                found = true;
            }
        }
        Err(if found {
            Error::PermissionDenied
        } else {
            Error::NotFound
        })
    }

    pub(crate) fn release_all(&mut self, owner: Owner) {
        for slot in &mut self.claims {
            if slot.is_some_and(|claim| claim.owner == owner) {
                *slot = None;
                self.len -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dma_pair_conflict_rolls_back_and_releases_for_next_owner() {
        let spi = Owner(1);
        let i2c = Owner(2);
        let rx = Resource::Dma(0x104);
        let tx = Resource::Dma(0x105);
        let pair = [Request::exclusive(rx), Request::exclusive(tx)];
        let mut manager = ResourceManager::<2>::new();

        manager.claim(i2c, pair[1]).unwrap();
        assert_eq!(manager.claim_all(spi, &pair), Err(Error::ResourceConflict));
        assert_eq!(manager.references(rx), 0);
        assert_eq!(manager.references(tx), 1);

        manager.release(i2c, tx).unwrap();
        manager.claim_all(spi, &pair).unwrap();
        assert_eq!(manager.claim(i2c, pair[0]), Err(Error::ResourceConflict));
        manager.release_all(spi);
        manager.claim_all(i2c, &pair).unwrap();
        assert_eq!(manager.by_owner(i2c).count(), 2);
        assert_eq!(manager.by_owner(spi).count(), 0);
    }
}
