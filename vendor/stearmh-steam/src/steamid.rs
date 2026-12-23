//! 64-bit Steam account identifiers.

use std::fmt;

/// Steam universe (only `Public` is used by consumer clients).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Universe {
    Invalid = 0,
    Public = 1,
    Beta = 2,
    Internal = 3,
    Dev = 4,
}

/// Steam account type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AccountType {
    Invalid = 0,
    Individual = 1,
    Multiseat = 2,
    GameServer = 3,
    AnonGameServer = 4,
    Pending = 5,
    ContentServer = 6,
    Clan = 7,
    Chat = 8,
    ConsoleUser = 9,
    AnonUser = 10,
}

impl AccountType {
    fn from_bits(v: u8) -> Self {
        match v {
            1 => Self::Individual,
            2 => Self::Multiseat,
            3 => Self::GameServer,
            4 => Self::AnonGameServer,
            5 => Self::Pending,
            6 => Self::ContentServer,
            7 => Self::Clan,
            8 => Self::Chat,
            9 => Self::ConsoleUser,
            10 => Self::AnonUser,
            _ => Self::Invalid,
        }
    }

    fn letter(self) -> char {
        match self {
            Self::Individual => 'U',
            Self::Multiseat => 'M',
            Self::GameServer => 'G',
            Self::AnonGameServer => 'A',
            Self::Pending => 'P',
            Self::ContentServer => 'C',
            Self::Clan => 'g',
            Self::Chat => 'T',
            Self::AnonUser => 'a',
            Self::Invalid | Self::ConsoleUser => 'I',
        }
    }
}

/// A packed 64-bit SteamID.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct SteamId(pub u64);

impl SteamId {
    /// Desktop instance used for individual accounts.
    pub const DESKTOP_INSTANCE: u32 = 1;

    /// Builds a SteamID from its components.
    pub const fn new(account_id: u32, instance: u32, ty: AccountType, universe: Universe) -> Self {
        Self(
            ((universe as u64) << 56)
                | ((ty as u64) << 52)
                | (((instance & 0xF_FFFF) as u64) << 32)
                | account_id as u64,
        )
    }

    /// An individual (user) account in the public universe.
    pub const fn individual(account_id: u32) -> Self {
        Self::new(
            account_id,
            Self::DESKTOP_INSTANCE,
            AccountType::Individual,
            Universe::Public,
        )
    }

    /// The SteamID used for anonymous logons.
    pub const fn anonymous() -> Self {
        Self::new(0, 0, AccountType::AnonUser, Universe::Public)
    }

    pub const fn account_id(self) -> u32 {
        (self.0 & 0xFFFF_FFFF) as u32
    }

    pub const fn instance(self) -> u32 {
        ((self.0 >> 32) & 0xF_FFFF) as u32
    }

    pub fn account_type(self) -> AccountType {
        AccountType::from_bits(((self.0 >> 52) & 0xF) as u8)
    }

    pub const fn universe_bits(self) -> u8 {
        (self.0 >> 56) as u8
    }

    /// Whether this is a valid individual user account.
    pub fn is_individual(self) -> bool {
        self.account_type() == AccountType::Individual && self.account_id() != 0
    }

    /// Steam3 textual form, e.g. `[U:1:22202]`.
    pub fn steam3(self) -> String {
        format!(
            "[{}:{}:{}]",
            self.account_type().letter(),
            self.universe_bits(),
            self.account_id()
        )
    }

    /// Legacy Steam2 textual form, e.g. `STEAM_1:0:11101`.
    pub fn steam2(self) -> String {
        let id = self.account_id();
        format!("STEAM_{}:{}:{}", self.universe_bits(), id & 1, id >> 1)
    }

    /// Community profile URL.
    pub fn profile_url(self) -> String {
        format!("https://steamcommunity.com/profiles/{}", self.0)
    }
}

impl fmt::Debug for SteamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SteamId({} {})", self.0, self.steam3())
    }
}

impl fmt::Display for SteamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<u64> for SteamId {
    fn from(v: u64) -> Self {
        Self(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ids() {
        let gaben = SteamId(76561197960287930);
        assert_eq!(gaben.account_id(), 22202);
        assert_eq!(gaben.steam3(), "[U:1:22202]");
        assert_eq!(gaben.steam2(), "STEAM_1:0:11101");
        assert_eq!(SteamId::individual(22202), gaben);
        assert!(gaben.is_individual());
        assert_eq!(SteamId::anonymous().account_type(), AccountType::AnonUser);
    }
}
