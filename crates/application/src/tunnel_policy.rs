//! Política pura de reconexión y de respuestas pendientes de los túneles.

use std::time::Duration;

use tuki_core::auth::AuthMethod;
use tuki_core::port_errors::TransportError;
use tuki_core::ports::HostKeyFingerprint;
use tuki_core::tunnel::TunnelFailure;

use crate::establish_connection::{ConnectError, EstablishOutcome};

/// Espera exponencial acotada entre intentos de conexión de un túnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    pub base: Duration,
    pub max: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            base: Duration::from_secs(1),
            max: Duration::from_secs(30),
        }
    }
}

/// Decisión de la política tras un fallo de conexión de un túnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelDecision {
    Retry,
    Fail(TunnelFailure),
}

/// Dato que la UI debe pedir una sola vez para reanudar un túnel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelPrompt {
    HostKey(HostKeyFingerprint),
    HostKeyChanged(HostKeyFingerprint),
    Password,
    Passphrase,
}

impl ReconnectPolicy {
    /// Devuelve `base * 2^attempt`, acotado por `max` y sin desbordar aunque `attempt` sea grande.
    pub fn delay(&self, attempt: u32) -> Duration {
        let mut delay = self.base.min(self.max);
        // 64 duplicaciones bastan para alcanzar `Duration::MAX`; el bucle nunca desborda.
        for _ in 0..attempt.min(64) {
            if delay >= self.max {
                break;
            }
            delay = delay.checked_mul(2).unwrap_or(self.max).min(self.max);
        }
        delay
    }
}

/// Clasifica un error de conexión para decidir si se reintenta o se muestra un fallo.
pub fn classify(error: &ConnectError, auth: &AuthMethod) -> TunnelDecision {
    if matches!(
        error,
        ConnectError::Transport(
            TransportError::Connect | TransportError::Io | TransportError::NotConnected
        )
    ) {
        return TunnelDecision::Retry;
    }
    let failure = match error {
        ConnectError::Transport(
            TransportError::AuthenticationRejected | TransportError::Authentication,
        ) => match auth {
            AuthMethod::Password { .. } => TunnelFailure::InvalidPassword,
            AuthMethod::PublicKey { .. } => TunnelFailure::InvalidKey,
        },
        ConnectError::Key(_) => TunnelFailure::InvalidKey,
        // Secret, HostKey y el resto de transportes son definitivos (ADR-005).
        _ => TunnelFailure::Connection,
    };
    TunnelDecision::Fail(failure)
}

/// Extrae el dato que el usuario debe aprobar explícitamente ante un error de conexión.
pub fn prompt_for_error(error: &ConnectError) -> Option<TunnelPrompt> {
    match error {
        ConnectError::HostKeyChanged { fingerprint } => {
            Some(TunnelPrompt::HostKeyChanged(fingerprint.clone()))
        }
        _ => None,
    }
}

/// Extrae, si hace falta, el dato que la UI debe pedir antes de reintentar.
pub fn classify_outcome(outcome: &EstablishOutcome) -> Option<TunnelPrompt> {
    match outcome {
        EstablishOutcome::Authenticated { .. } => None,
        EstablishOutcome::NeedsHostKeyApproval { fingerprint } => {
            Some(TunnelPrompt::HostKey(fingerprint.clone()))
        }
        EstablishOutcome::NeedsPassword => Some(TunnelPrompt::Password),
        EstablishOutcome::NeedsPassphrase => Some(TunnelPrompt::Passphrase),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tuki_core::auth::{AuthMethod, KeyRef};
    use tuki_core::port_errors::{HostKeyError, KeyError, SecretError, TransportError};
    use tuki_core::ports::HostKeyFingerprint;
    use tuki_core::tunnel::TunnelFailure;

    use crate::establish_connection::{ConnectError, EstablishOutcome};

    use super::{
        ReconnectPolicy, TunnelDecision, TunnelPrompt, classify, classify_outcome, prompt_for_error,
    };

    fn fp() -> HostKeyFingerprint {
        HostKeyFingerprint::new("SHA256:abc").unwrap()
    }
    fn password() -> AuthMethod {
        AuthMethod::Password { remember: false }
    }
    fn public_key() -> AuthMethod {
        AuthMethod::PublicKey {
            key: KeyRef::new("~/.ssh/id_ed25519").unwrap(),
            has_passphrase: true,
        }
    }

    #[test]
    fn should_give_exponential_delays_capped_at_max() {
        let policy = ReconnectPolicy::default();
        for (attempt, seconds) in [1, 2, 4, 8, 16, 30, 30].into_iter().enumerate() {
            assert_eq!(
                policy.delay(attempt as u32),
                Duration::from_secs(seconds),
                "intento {attempt}"
            );
        }
        assert_eq!(policy.delay(1000), Duration::from_secs(30));
    }

    #[test]
    fn should_retry_when_transport_error_is_recoverable() {
        for error in [
            TransportError::Connect,
            TransportError::Io,
            TransportError::NotConnected,
        ] {
            assert_eq!(
                classify(&ConnectError::Transport(error), &password()),
                TunnelDecision::Retry
            );
        }
    }

    #[test]
    fn should_fail_with_invalid_password_when_authentication_fails_with_password() {
        for error in [
            TransportError::Authentication,
            TransportError::AuthenticationRejected,
        ] {
            assert_eq!(
                classify(&ConnectError::Transport(error), &password()),
                TunnelDecision::Fail(TunnelFailure::InvalidPassword)
            );
        }
    }

    #[test]
    fn should_fail_with_invalid_key_when_authentication_fails_with_public_key() {
        for error in [
            TransportError::Authentication,
            TransportError::AuthenticationRejected,
        ] {
            assert_eq!(
                classify(&ConnectError::Transport(error), &public_key()),
                TunnelDecision::Fail(TunnelFailure::InvalidKey)
            );
        }
    }

    #[test]
    fn should_fail_with_invalid_key_when_key_cannot_be_loaded() {
        for error in [
            KeyError::WrongPassphrase,
            KeyError::PassphraseRequired,
            KeyError::UnsupportedFormat,
            KeyError::NotFound,
            KeyError::Io,
        ] {
            assert_eq!(
                classify(&ConnectError::Key(error), &password()),
                TunnelDecision::Fail(TunnelFailure::InvalidKey)
            );
        }
    }

    #[test]
    fn should_prompt_with_the_fingerprint_when_host_key_changed() {
        assert_eq!(
            prompt_for_error(&ConnectError::HostKeyChanged { fingerprint: fp() }),
            Some(TunnelPrompt::HostKeyChanged(fp()))
        );
        assert_eq!(
            prompt_for_error(&ConnectError::Transport(TransportError::Authentication)),
            None
        );
    }

    #[test]
    fn should_fail_with_connection_when_secret_or_host_key_error() {
        for error in [SecretError::Unavailable, SecretError::Io] {
            assert_eq!(
                classify(&ConnectError::Secret(error), &password()),
                TunnelDecision::Fail(TunnelFailure::Connection)
            );
        }
        for error in [HostKeyError::InvalidFingerprint, HostKeyError::Io] {
            assert_eq!(
                classify(&ConnectError::HostKey(error), &password()),
                TunnelDecision::Fail(TunnelFailure::Connection)
            );
        }
    }

    #[test]
    fn should_fail_with_connection_when_other_transport_error_occurs() {
        for error in [
            TransportError::OpenPty,
            TransportError::Resize,
            TransportError::Close,
        ] {
            assert_eq!(
                classify(&ConnectError::Transport(error), &password()),
                TunnelDecision::Fail(TunnelFailure::Connection)
            );
        }
        assert_eq!(
            classify(&ConnectError::Close, &password()),
            TunnelDecision::Fail(TunnelFailure::Connection)
        );
    }

    #[test]
    fn should_return_the_pending_prompt_when_connection_needs_a_value() {
        assert_eq!(
            classify_outcome(&EstablishOutcome::NeedsHostKeyApproval { fingerprint: fp() }),
            Some(TunnelPrompt::HostKey(fp()))
        );
        assert_eq!(
            classify_outcome(&EstablishOutcome::NeedsPassword),
            Some(TunnelPrompt::Password)
        );
        assert_eq!(
            classify_outcome(&EstablishOutcome::NeedsPassphrase),
            Some(TunnelPrompt::Passphrase)
        );
        assert_eq!(
            classify_outcome(&EstablishOutcome::Authenticated {
                connection: tuki_core::ports::ConnectionId::new(1)
            }),
            None
        );
    }
}
