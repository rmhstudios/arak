//! Steam enumerations that are not part of the protobuf definitions.

macro_rules! open_enum {
    ($(#[$m:meta])* $name:ident : $repr:ty { $($variant:ident = $val:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)*
            /// A value this client does not know by name.
            Other($repr),
        }

        impl From<$repr> for $name {
            fn from(v: $repr) -> Self {
                match v {
                    $($val => Self::$variant,)*
                    other => Self::Other(other),
                }
            }
        }

        impl From<$name> for $repr {
            fn from(v: $name) -> $repr {
                match v {
                    $($name::$variant => $val,)*
                    $name::Other(o) => o,
                }
            }
        }
    };
}

open_enum! {
    /// Result codes returned by Steam services.
    EResult: i32 {
        Invalid = 0, Ok = 1, Fail = 2, NoConnection = 3, InvalidPassword = 5,
        LoggedInElsewhere = 6, InvalidProtocolVer = 7, InvalidParam = 8, FileNotFound = 9,
        Busy = 10, InvalidState = 11, InvalidName = 12, InvalidEmail = 13, DuplicateName = 14,
        AccessDenied = 15, Timeout = 16, Banned = 17, AccountNotFound = 18, InvalidSteamID = 19,
        ServiceUnavailable = 20, NotLoggedOn = 21, Pending = 22, EncryptionFailure = 23,
        InsufficientPrivilege = 24, LimitExceeded = 25, Revoked = 26, Expired = 27,
        AlreadyRedeemed = 28, DuplicateRequest = 29, AlreadyOwned = 30, IPNotFound = 31,
        PersistFailed = 32, LockingFailed = 33, LogonSessionReplaced = 34, ConnectFailed = 35,
        HandshakeFailed = 36, IOFailure = 37, RemoteDisconnect = 38, Blocked = 40, Ignored = 41,
        NoMatch = 42, AccountDisabled = 43, ServiceReadOnly = 44, AccountNotFeatured = 45,
        AdministratorOK = 46, ContentVersion = 47, TryAnotherCM = 48, PasswordRequiredToKickSession = 49,
        AlreadyLoggedInElsewhere = 50, Suspended = 51, Cancelled = 52, DataCorruption = 53,
        DiskFull = 54, RemoteCallFailed = 55, AccountLogonDenied = 63, CannotUseOldPassword = 64,
        InvalidLoginAuthCode = 65, AccountLogonDeniedNoMail = 66, HardwareNotCapableOfIPT = 67,
        IPTInitError = 68, ParentalControlRestricted = 69, FacebookQueryError = 70,
        ExpiredLoginAuthCode = 71, IPLoginRestrictionFailed = 72, AccountLockedDown = 73,
        RateLimitExceeded = 84, AccountLoginDeniedNeedTwoFactor = 85, ItemDeleted = 86,
        AccountLoginDeniedThrottle = 87, TwoFactorCodeMismatch = 88, TwoFactorActivationCodeMismatch = 89,
        NotModified = 91, TimeNotSynced = 93, SmsCodeFailed = 94, AccountLimitExceeded = 95,
        AccountActivityLimitExceeded = 96, PhoneActivityLimitExceeded = 97, RefundToWallet = 98,
        EmailSendFailure = 99, NotSettled = 100, NeedCaptcha = 101, GSLTDenied = 102,
        GSOwnerDenied = 103, InvalidItemType = 104, IPBanned = 105, GSLTExpired = 106,
        InsufficientFunds = 107, TooManyPending = 108, NoSiteLicensesFound = 109,
        WGNetworkSendExceeded = 110, AccountNotFriends = 111, LimitedUserAccount = 112,
        CantRemoveItem = 113, AccountDeleted = 114, ExistingUserCancelledLicense = 115,
        CommunityCooldown = 116, NoLauncherSpecified = 117, MustAgreeToSSA = 118,
        LauncherMigrated = 119, SteamRealmMismatch = 120, InvalidSignature = 121,
        ParseFailure = 122, NoVerifiedPhone = 123, InsufficientBattery = 124,
        ChargerRequired = 125, CachedCredentialInvalid = 126, PhoneNumberIsVOIP = 127,
    }
}

impl EResult {
    pub fn is_ok(self) -> bool {
        self == EResult::Ok
    }
}

impl std::fmt::Display for EResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EResult::Other(v) => write!(f, "EResult({v})"),
            other => write!(f, "{other:?} ({})", i32::from(*other)),
        }
    }
}

open_enum! {
    /// Online status of a user.
    EPersonaState: u32 {
        Offline = 0, Online = 1, Busy = 2, Away = 3, Snooze = 4, LookingToTrade = 5, LookingToPlay = 6, Invisible = 7,
    }
}

impl EPersonaState {
    /// Label shown in the friends list, matching the official client wording.
    pub fn label(self) -> &'static str {
        match self {
            Self::Offline => "Offline",
            Self::Online | Self::LookingToTrade | Self::LookingToPlay => "Online",
            Self::Busy => "Do Not Disturb",
            Self::Away => "Away",
            Self::Snooze => "Snooze",
            Self::Invisible => "Invisible",
            Self::Other(_) => "Unknown",
        }
    }

    pub fn is_online(self) -> bool {
        !matches!(self, Self::Offline | Self::Invisible | Self::Other(_))
    }
}

open_enum! {
    /// Relationship between the local user and another account.
    EFriendRelationship: u32 {
        None = 0, Blocked = 1, RequestRecipient = 2, Friend = 3, RequestInitiator = 4,
        Ignored = 5, IgnoredFriend = 6,
    }
}

open_enum! {
    /// Kind of chat entry.
    EChatEntryType: i32 {
        Invalid = 0, ChatMsg = 1, Typing = 2, InviteGame = 3, LeftConversation = 6, Entered = 7,
        WasKicked = 8, WasBanned = 9, Disconnected = 10, HistoricalChat = 11, LinkBlocked = 14,
    }
}

/// Operating system type reported at logon (subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EOSType {
    Windows11,
    MacOS,
    Linux,
}

impl EOSType {
    /// The OS this binary was compiled for.
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows11
        } else if cfg!(target_os = "macos") {
            Self::MacOS
        } else {
            Self::Linux
        }
    }

    pub const fn value(self) -> i32 {
        match self {
            Self::Windows11 => 20,
            Self::MacOS => -102,
            Self::Linux => -203,
        }
    }
}

/// Persona-state request flags (`EClientPersonaStateFlag`).
pub mod persona_flags {
    pub const STATUS: u32 = 1;
    pub const PLAYER_NAME: u32 = 2;
    pub const QUERY_PORT: u32 = 4;
    pub const SOURCE_ID: u32 = 8;
    pub const PRESENCE: u32 = 16;
    pub const LAST_SEEN: u32 = 64;
    pub const USER_CLAN_RANK: u32 = 128;
    pub const GAME_EXTRA_INFO: u32 = 256;
    pub const GAME_DATA_BLOB: u32 = 512;
    pub const CLAN_DATA: u32 = 1024;
    pub const FACEBOOK: u32 = 2048;
    pub const RICH_PRESENCE: u32 = 4096;
    pub const BROADCAST: u32 = 8192;
    pub const WATCHING: u32 = 16384;

    /// The flags the official client requests for friends.
    pub const DEFAULT: u32 = STATUS
        | PLAYER_NAME
        | QUERY_PORT
        | SOURCE_ID
        | PRESENCE
        | LAST_SEEN
        | GAME_EXTRA_INFO
        | RICH_PRESENCE;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        assert_eq!(EResult::from(1), EResult::Ok);
        assert_eq!(i32::from(EResult::TwoFactorCodeMismatch), 88);
        assert_eq!(EResult::from(9999), EResult::Other(9999));
        assert_eq!(EPersonaState::from(3).label(), "Away");
    }
}
