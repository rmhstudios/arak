//! Account authentication through the `Authentication` unified service.
//!
//! This implements the same flow as the official client:
//!
//! 1. Fetch the account's RSA key and encrypt the password with it
//!    (or start a QR session for the mobile app to approve).
//! 2. Satisfy any Steam Guard challenge (email code, authenticator code,
//!    or approval in the mobile app).
//! 3. Poll until Steam issues a **refresh token**, which is then used to log on.
//!
//! The plaintext password never leaves this function except RSA-encrypted
//! to Valve, and is never stored. Only the refresh token should be persisted,
//! and only in the operating system's credential store.

use std::time::Duration;

use base64::Engine as _;
use rsa::{BoxedUint, PublicKey};
use stearmh_proto as pb;

use crate::enums::{EOSType, EResult};
use crate::{Error, SteamClient, SteamId};

/// `EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient`.
const PLATFORM_STEAM_CLIENT: i32 = 1;

/// A way Steam is willing to confirm this sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// No further action needed.
    None,
    /// A code was emailed to an address at `domain`.
    EmailCode { domain: String },
    /// A code from the Steam Mobile authenticator.
    DeviceCode,
    /// Approve the sign-in in the Steam Mobile app.
    DeviceConfirmation,
    /// Click the link in the email that was sent.
    EmailConfirmation,
    /// A remembered-machine token satisfied the challenge.
    MachineToken,
    /// A confirmation type this client does not recognise.
    Unknown(i32),
}

impl Confirmation {
    fn from_proto(c: &pb::CAuthenticationAllowedConfirmation) -> Self {
        match c.confirmation_type.unwrap_or(0) {
            1 => Self::None,
            2 => Self::EmailCode {
                domain: c.associated_message.clone().unwrap_or_default(),
            },
            3 => Self::DeviceCode,
            4 => Self::DeviceConfirmation,
            5 => Self::EmailConfirmation,
            6 => Self::MachineToken,
            other => Self::Unknown(other),
        }
    }

    /// Whether the user has to type a code.
    pub fn needs_code(&self) -> bool {
        matches!(self, Self::EmailCode { .. } | Self::DeviceCode)
    }

    fn guard_type(&self) -> Option<i32> {
        match self {
            Self::EmailCode { .. } => Some(2),
            Self::DeviceCode => Some(3),
            _ => None,
        }
    }
}

/// Tokens issued by a completed sign-in.
#[derive(Clone)]
pub struct Tokens {
    pub account_name: String,
    pub steam_id: SteamId,
    pub refresh_token: String,
    pub access_token: String,
    /// Remember-this-device data to pass back on the next credential sign-in.
    pub guard_data: Option<String>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print secrets, even in debug logs.
        f.debug_struct("Tokens")
            .field("account_name", &self.account_name)
            .field("steam_id", &self.steam_id)
            .finish_non_exhaustive()
    }
}

/// An in-progress sign-in.
#[derive(Debug)]
pub struct AuthSession {
    client: SteamClient,
    client_id: u64,
    request_id: Vec<u8>,
    steam_id: SteamId,
    interval: Duration,
    /// Challenge URL to encode as a QR code (QR sessions only). Refreshes while polling.
    pub challenge_url: Option<String>,
    /// Ways Steam will accept to confirm the sign-in, in Steam's preferred order.
    pub confirmations: Vec<Confirmation>,
}

fn device_details() -> pb::CAuthenticationDeviceDetails {
    pb::CAuthenticationDeviceDetails {
        device_friendly_name: Some(device_name()),
        platform_type: Some(PLATFORM_STEAM_CLIENT),
        os_type: Some(EOSType::current().value()),
        ..Default::default()
    }
}

fn device_name() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    if host.is_empty() {
        "Arak".to_owned()
    } else {
        format!("Arak ({host})")
    }
}

/// Encrypts `password` with Steam's RSA key (PKCS#1 v1.5), returning base64.
pub fn encrypt_password(
    password: &str,
    modulus_hex: &str,
    exponent_hex: &str,
) -> Result<String, Error> {
    let n = hex::decode(modulus_hex).map_err(|_| Error::Auth("invalid RSA modulus".into()))?;
    let e = hex::decode(exponent_hex).map_err(|_| Error::Auth("invalid RSA exponent".into()))?;
    let key = PublicKey::new(
        BoxedUint::from_be_slice_vartime(&n),
        BoxedUint::from_be_slice_vartime(&e),
    )
    .map_err(|e| Error::Auth(format!("invalid RSA key: {e}")))?;
    // Steam's Authentication service requires PKCS#1 v1.5 padding.
    let encrypted = key
        .pkcs1v15_encrypt(password.as_bytes())
        .map_err(|e| Error::Auth(format!("RSA encryption failed: {e}")))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(encrypted))
}

impl AuthSession {
    /// Starts a sign-in with account name and password.
    pub async fn with_credentials(
        client: &SteamClient,
        account_name: &str,
        password: &str,
        guard_data: Option<String>,
    ) -> Result<Self, Error> {
        let key: pb::CAuthenticationGetPasswordRsaPublicKeyResponse = client
            .call(
                "Authentication.GetPasswordRSAPublicKey#1",
                &pb::CAuthenticationGetPasswordRsaPublicKeyRequest {
                    account_name: Some(account_name.to_owned()),
                },
            )
            .await?;
        let encrypted = encrypt_password(
            password,
            key.publickey_mod.as_deref().unwrap_or_default(),
            key.publickey_exp.as_deref().unwrap_or_default(),
        )?;

        let req = pb::CAuthenticationBeginAuthSessionViaCredentialsRequest {
            device_friendly_name: Some(device_name()),
            account_name: Some(account_name.to_owned()),
            encrypted_password: Some(encrypted),
            encryption_timestamp: key.timestamp,
            remember_login: Some(true),
            platform_type: Some(PLATFORM_STEAM_CLIENT),
            persistence: Some(pb::ESessionPersistence::KESessionPersistencePersistent as i32),
            website_id: Some("Client".into()),
            device_details: Some(device_details()),
            guard_data,
            ..Default::default()
        };
        let resp: pb::CAuthenticationBeginAuthSessionViaCredentialsResponse = client
            .call("Authentication.BeginAuthSessionViaCredentials#1", &req)
            .await
            .map_err(map_bad_password)?;

        Ok(Self {
            client: client.clone(),
            client_id: resp.client_id.unwrap_or_default(),
            request_id: resp.request_id.unwrap_or_default(),
            steam_id: SteamId(resp.steamid.unwrap_or_default()),
            interval: poll_interval(resp.interval),
            challenge_url: None,
            confirmations: resp
                .allowed_confirmations
                .iter()
                .map(Confirmation::from_proto)
                .collect(),
        })
    }

    /// Starts a QR-code sign-in to be approved from the Steam Mobile app.
    pub async fn with_qr(client: &SteamClient) -> Result<Self, Error> {
        let req = pb::CAuthenticationBeginAuthSessionViaQrRequest {
            device_friendly_name: Some(device_name()),
            platform_type: Some(PLATFORM_STEAM_CLIENT),
            device_details: Some(device_details()),
            website_id: Some("Client".into()),
        };
        let resp: pb::CAuthenticationBeginAuthSessionViaQrResponse = client
            .call("Authentication.BeginAuthSessionViaQR#1", &req)
            .await?;
        Ok(Self {
            client: client.clone(),
            client_id: resp.client_id.unwrap_or_default(),
            request_id: resp.request_id.unwrap_or_default(),
            steam_id: SteamId::default(),
            interval: poll_interval(resp.interval),
            challenge_url: resp.challenge_url,
            confirmations: resp
                .allowed_confirmations
                .iter()
                .map(Confirmation::from_proto)
                .collect(),
        })
    }

    /// Submits a Steam Guard code for the given confirmation kind.
    pub async fn submit_code(&self, confirmation: &Confirmation, code: &str) -> Result<(), Error> {
        let code_type = confirmation
            .guard_type()
            .ok_or_else(|| Error::Auth("this confirmation does not take a code".into()))?;
        let req = pb::CAuthenticationUpdateAuthSessionWithSteamGuardCodeRequest {
            client_id: Some(self.client_id),
            steamid: Some(self.steam_id.0),
            code: Some(code.trim().to_owned()),
            code_type: Some(code_type),
        };
        let _: pb::CAuthenticationUpdateAuthSessionWithSteamGuardCodeResponse = self
            .client
            .call("Authentication.UpdateAuthSessionWithSteamGuardCode#1", &req)
            .await
            .map_err(|e| match e {
                Error::Service {
                    result: EResult::TwoFactorCodeMismatch | EResult::InvalidLoginAuthCode,
                    ..
                } => Error::Auth("That code is incorrect. Please try again.".into()),
                Error::Service {
                    result: EResult::Expired | EResult::ExpiredLoginAuthCode,
                    ..
                } => Error::Auth("That code has expired. Please request a new one.".into()),
                other => other,
            })?;
        Ok(())
    }

    /// Polls once. Returns tokens when the sign-in completed.
    pub async fn poll(&mut self) -> Result<Option<Tokens>, Error> {
        let req = pb::CAuthenticationPollAuthSessionStatusRequest {
            client_id: Some(self.client_id),
            request_id: Some(self.request_id.clone()),
            ..Default::default()
        };
        let resp: pb::CAuthenticationPollAuthSessionStatusResponse = self
            .client
            .call("Authentication.PollAuthSessionStatus#1", &req)
            .await?;
        if let Some(new_id) = resp.new_client_id {
            self.client_id = new_id;
        }
        if let Some(url) = resp.new_challenge_url.filter(|u| !u.is_empty()) {
            self.challenge_url = Some(url);
        }
        match resp.refresh_token.filter(|t| !t.is_empty()) {
            Some(refresh_token) => {
                let steam_id = if self.steam_id.0 != 0 {
                    self.steam_id
                } else {
                    steam_id_from_jwt(&refresh_token).unwrap_or_default()
                };
                Ok(Some(Tokens {
                    account_name: resp.account_name.unwrap_or_default(),
                    steam_id,
                    refresh_token,
                    access_token: resp.access_token.unwrap_or_default(),
                    guard_data: resp.new_guard_data.filter(|g| !g.is_empty()),
                }))
            }
            None => Ok(None),
        }
    }

    /// Polls until the sign-in completes (or fails / times out after ~3 minutes).
    pub async fn wait(&mut self) -> Result<Tokens, Error> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            if let Some(tokens) = self.poll().await? {
                return Ok(tokens);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            tokio::time::sleep(self.interval).await;
        }
    }

    /// Recommended delay between polls.
    pub fn interval(&self) -> Duration {
        self.interval
    }
}

fn poll_interval(secs: Option<f32>) -> Duration {
    Duration::from_secs_f32(
        secs.filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(5.0)
            .clamp(1.0, 30.0),
    )
}

fn map_bad_password(e: Error) -> Error {
    match e {
        Error::Service { result: EResult::InvalidPassword, .. } => {
            Error::Auth("Please check your password and account name and try again.".into())
        }
        Error::Service { result: EResult::RateLimitExceeded | EResult::AccountLoginDeniedThrottle, .. } => {
            Error::Auth("There have been too many sign in failures from your network recently. Please wait and try again later.".into())
        }
        other => other,
    }
}

/// Extracts the `sub` (SteamID) claim from a Steam JWT without verifying it.
/// Only used to label the account locally; Steam validates the token itself.
pub fn steam_id_from_jwt(token: &str) -> Option<SteamId> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    json.get("sub")?.as_str()?.parse().ok().map(SteamId)
}

/// Expiry (unix seconds) of a Steam JWT, if readable.
pub fn jwt_expiry(token: &str) -> Option<u64> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    json.get("exp")?.as_u64()
}

/// Mints a short-lived access token from a refresh token. The Steam website
/// accepts it in the `steamLoginSecure` cookie, which is how the embedded
/// store and community pages are signed in.
pub async fn web_access_token(
    client: &SteamClient,
    refresh_token: &str,
    steam_id: SteamId,
) -> Result<String, Error> {
    let resp: pb::CAuthenticationAccessTokenGenerateForAppResponse = client
        .call(
            "Authentication.GenerateAccessTokenForApp#1",
            &pb::CAuthenticationAccessTokenGenerateForAppRequest {
                refresh_token: Some(refresh_token.to_owned()),
                steamid: Some(steam_id.0),
                renewal_type: None,
            },
        )
        .await?;
    resp.access_token
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::Auth("Steam did not issue a web access token".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsa_round_trip() {
        use rsa::Generate;
        use rsa::traits::PublicKeyParts;
        let private = rsa::PrivateKey::generate();
        let public = private.to_public_key();
        let modulus = hex::encode(public.n().to_be_bytes());
        let exponent = hex::encode(public.e().to_be_bytes());
        let out = encrypt_password("hunter2", &modulus, &exponent).unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(out)
            .unwrap();
        assert_eq!(private.pkcs1v15_decrypt(&raw).unwrap(), b"hunter2");
    }

    #[test]
    fn jwt_subject() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"sub":"76561197960287930","exp":1900000000}"#);
        let token = format!("eyJhbGciOiJFZERTQSJ9.{payload}.sig");
        assert_eq!(steam_id_from_jwt(&token), Some(SteamId(76561197960287930)));
        assert_eq!(jwt_expiry(&token), Some(1_900_000_000));
        assert_eq!(steam_id_from_jwt("garbage"), None);
    }

    #[test]
    fn confirmations() {
        let c = Confirmation::from_proto(&pb::CAuthenticationAllowedConfirmation {
            confirmation_type: Some(2),
            associated_message: Some("example.com".into()),
        });
        assert_eq!(
            c,
            Confirmation::EmailCode {
                domain: "example.com".into()
            }
        );
        assert!(c.needs_code());
        assert!(!Confirmation::DeviceConfirmation.needs_code());
    }
}
