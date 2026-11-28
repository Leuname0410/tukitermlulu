//! Negociación SOCKS5 mínima (RFC 1928) para túneles dinámicos.

use std::net::{Ipv4Addr, Ipv6Addr};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const VERSION: u8 = 5;
const NO_AUTH: u8 = 0;
const NO_ACCEPTABLE: u8 = 0xFF;
const CONNECT: u8 = 1;
const ATYP_IPV4: u8 = 1;
const ATYP_DOMAIN: u8 = 3;
const ATYP_IPV6: u8 = 4;
const MAX_METHODS: usize = 255;
const MAX_REQUEST: usize = 4 + 1 + MAX_METHODS + 2;

/// Petición SOCKS5 decodificada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SocksRequest {
    Connect { host: String, port: u16 },
}

/// Fallo tipado al negociar o decodificar SOCKS5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SocksError {
    Version,
    NoAcceptableMethod,
    CommandNotSupported,
    AddressTypeNotSupported,
    InvalidDomain,
    Reserved,
    Incomplete,
    Io,
}

impl SocksError {
    /// Código REP de RFC 1928 para responder antes de cerrar.
    pub(crate) fn rep(self) -> u8 {
        match self {
            Self::CommandNotSupported => 0x07,
            _ => 0x08,
        }
    }
}

/// Número de métodos del saludo; valida la versión y los dos primeros bytes.
pub(crate) fn greeting_len(header: &[u8]) -> Result<usize, SocksError> {
    match (header.first(), header.get(1)) {
        (Some(&VERSION), Some(&count)) => Ok(usize::from(count)),
        (Some(_), Some(_)) => Err(SocksError::Version),
        _ => Err(SocksError::Incomplete),
    }
}

/// Comprueba el saludo completo y exige el método sin autenticación.
pub(crate) fn parse_greeting(bytes: &[u8]) -> Result<(), SocksError> {
    let count = greeting_len(bytes)?;
    let methods = bytes.get(2..2 + count).ok_or(SocksError::Incomplete)?;
    if methods.contains(&NO_AUTH) {
        Ok(())
    } else {
        Err(SocksError::NoAcceptableMethod)
    }
}

/// Longitud total de la petición a partir de su cabecera de cinco bytes.
fn request_len(header: &[u8]) -> Result<usize, SocksError> {
    let (Some(&version), Some(&command), Some(&reserved), Some(&atyp), Some(&extra)) = (
        header.first(),
        header.get(1),
        header.get(2),
        header.get(3),
        header.get(4),
    ) else {
        return Err(SocksError::Incomplete);
    };
    if version != VERSION {
        return Err(SocksError::Version);
    }
    if command != CONNECT {
        return Err(SocksError::CommandNotSupported);
    }
    if reserved != 0 {
        return Err(SocksError::Reserved);
    }
    match atyp {
        ATYP_IPV4 => Ok(10),
        ATYP_DOMAIN if extra == 0 => Err(SocksError::InvalidDomain),
        ATYP_DOMAIN => Ok(7 + usize::from(extra)),
        ATYP_IPV6 => Ok(22),
        _ => Err(SocksError::AddressTypeNotSupported),
    }
}

/// Decodifica una petición CONNECT completa, sin leer más allá de su longitud.
pub(crate) fn parse_request(bytes: &[u8]) -> Result<SocksRequest, SocksError> {
    let len = request_len(bytes)?;
    let body = bytes.get(..len).ok_or(SocksError::Incomplete)?;
    let port = match (body.get(len - 2), body.get(len - 1)) {
        (Some(&high), Some(&low)) => u16::from_be_bytes([high, low]),
        _ => return Err(SocksError::Incomplete),
    };
    let atyp = *body.get(3).ok_or(SocksError::Incomplete)?;
    let host = match atyp {
        ATYP_IPV4 => match (body.get(4), body.get(5), body.get(6), body.get(7)) {
            (Some(&a), Some(&b), Some(&c), Some(&d)) => Ipv4Addr::new(a, b, c, d).to_string(),
            _ => return Err(SocksError::Incomplete),
        },
        ATYP_DOMAIN => {
            let length = usize::from(*body.get(4).ok_or(SocksError::Incomplete)?);
            let raw = body.get(5..5 + length).ok_or(SocksError::Incomplete)?;
            let Ok(host) = std::str::from_utf8(raw) else {
                return Err(SocksError::InvalidDomain);
            };
            host.to_owned()
        }
        ATYP_IPV6 => {
            let raw = body.get(4..20).ok_or(SocksError::Incomplete)?;
            let (pairs, _) = raw.as_chunks::<2>();
            let mut segments = [0_u16; 8];
            for (segment, [high, low]) in segments.iter_mut().zip(pairs) {
                *segment = u16::from_be_bytes([*high, *low]);
            }
            Ipv6Addr::from(segments).to_string()
        }
        _ => return Err(SocksError::AddressTypeNotSupported),
    };
    Ok(SocksRequest::Connect { host, port })
}

/// Lee exactamente el número de bytes pedido, sin buffers sin tope.
async fn read_exact<S>(stream: &mut S, buffer: &mut [u8]) -> Result<(), SocksError>
where
    S: AsyncRead + Unpin,
{
    stream
        .read_exact(buffer)
        .await
        .map(|_| ())
        .map_err(|error| {
            tracing::warn!(event = "tunnel", operation = "socks_read", result = ?error);
            SocksError::Incomplete
        })
}

async fn write_all<S>(stream: &mut S, bytes: &[u8]) -> Result<(), SocksError>
where
    S: AsyncWrite + Unpin,
{
    stream.write_all(bytes).await.map_err(|error| {
        tracing::warn!(event = "tunnel", operation = "socks_write", result = ?error);
        SocksError::Io
    })
}

/// Envía una respuesta SOCKS5 con BND `0.0.0.0:0`.
async fn reply<S>(stream: &mut S, rep: u8) -> Result<(), SocksError>
where
    S: AsyncWrite + Unpin,
{
    write_all(stream, &[VERSION, rep, 0, ATYP_IPV4, 0, 0, 0, 0, 0, 0]).await
}

/// Responde `REP=00` una vez abierto el canal SSH.
pub(crate) async fn accept<S>(stream: &mut S) -> Result<(), SocksError>
where
    S: AsyncWrite + Unpin,
{
    reply(stream, 0).await
}

/// Responde `REP=05` cuando el destino rechaza la conexión.
pub(crate) async fn reject<S>(stream: &mut S) -> Result<(), SocksError>
where
    S: AsyncWrite + Unpin,
{
    reply(stream, 0x05).await
}

/// Negocia el saludo y el CONNECT leyendo solo las longitudes anunciadas.
pub(crate) async fn negotiate<S>(stream: &mut S) -> Result<SocksRequest, SocksError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let result = negotiate_inner(stream).await;
    tracing::debug!(
        event = "tunnel",
        operation = "socks_negotiate",
        result = if result.is_ok() { "ok" } else { "failed" }
    );
    result
}

/// Negociación real, separada para registrar el resultado en todos los retornos.
async fn negotiate_inner<S>(stream: &mut S) -> Result<SocksRequest, SocksError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut header = [0_u8; 2];
    read_exact(stream, &mut header).await?;
    let count = match greeting_len(&header) {
        Ok(count) => count,
        Err(error) => {
            if let Err(write_error) = reply(stream, NO_ACCEPTABLE).await {
                tracing::warn!(event = "tunnel", operation = "socks_reply", result = ?write_error);
            }
            return Err(error);
        }
    };
    let mut methods = [0_u8; MAX_METHODS];
    read_exact(stream, &mut methods[..count]).await?;
    let mut greeting = [0_u8; 2 + MAX_METHODS];
    greeting[..2].copy_from_slice(&header);
    greeting[2..2 + count].copy_from_slice(&methods[..count]);
    match parse_greeting(&greeting[..2 + count]) {
        Ok(()) => {}
        Err(error) => {
            if let Err(write_error) = reply(stream, NO_ACCEPTABLE).await {
                tracing::warn!(event = "tunnel", operation = "socks_reply", result = ?write_error);
            }
            return Err(error);
        }
    }
    write_all(stream, &[VERSION, NO_AUTH]).await?;

    let mut head = [0_u8; 5];
    read_exact(stream, &mut head).await?;
    let len = match request_len(&head) {
        Ok(len) => len,
        Err(error) => {
            if let Err(write_error) = reply(stream, error.rep()).await {
                tracing::warn!(event = "tunnel", operation = "socks_reply", result = ?write_error);
            }
            return Err(error);
        }
    };
    let mut body = [0_u8; MAX_REQUEST];
    body[..5].copy_from_slice(&head);
    read_exact(stream, &mut body[5..len]).await?;
    match parse_request(&body[..len]) {
        Ok(request) => Ok(request),
        Err(error) => {
            if let Err(write_error) = reply(stream, error.rep()).await {
                tracing::warn!(event = "tunnel", operation = "socks_reply", result = ?write_error);
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SocksError, SocksRequest, parse_greeting, parse_request};

    /// Construye una petición CONNECT con la dirección ya codificada.
    fn request(atyp: u8, address: &[u8], port: u16) -> Vec<u8> {
        let mut bytes = vec![5, 1, 0, atyp];
        bytes.extend_from_slice(address);
        bytes.extend_from_slice(&port.to_be_bytes());
        bytes
    }

    #[test]
    fn should_decode_ipv4_ipv6_and_domain_when_parsing_a_connect_request() {
        let ipv4 = request(1, &[127, 0, 0, 1], 22);
        assert_eq!(
            parse_request(&ipv4),
            Ok(SocksRequest::Connect {
                host: "127.0.0.1".to_owned(),
                port: 22
            })
        );
        let ipv6 = request(4, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 22);
        assert_eq!(
            parse_request(&ipv6),
            Ok(SocksRequest::Connect {
                host: "::1".to_owned(),
                port: 22
            })
        );
        let domain = request(
            3,
            &[
                11, b'e', b'x', b'a', b'm', b'p', b'l', b'e', b'.', b'c', b'o', b'm',
            ],
            22,
        );
        assert_eq!(
            parse_request(&domain),
            Ok(SocksRequest::Connect {
                host: "example.com".to_owned(),
                port: 22
            })
        );
    }

    #[test]
    fn should_reject_when_request_version_is_four() {
        let mut bytes = request(1, &[127, 0, 0, 1], 22);
        bytes[0] = 4;
        assert_eq!(parse_request(&bytes), Err(SocksError::Version));
    }

    #[test]
    fn should_reject_bind_when_parsing_a_request() {
        let mut bytes = request(1, &[127, 0, 0, 1], 22);
        bytes[1] = 2;
        assert_eq!(parse_request(&bytes), Err(SocksError::CommandNotSupported));
    }

    #[test]
    fn should_reject_unknown_address_type_when_parsing_a_request() {
        assert_eq!(
            parse_request(&request(9, &[127, 0, 0, 1], 22)),
            Err(SocksError::AddressTypeNotSupported)
        );
    }

    #[test]
    fn should_reject_when_domain_length_is_zero() {
        assert_eq!(
            parse_request(&request(3, &[0], 22)),
            Err(SocksError::InvalidDomain)
        );
    }

    #[test]
    fn should_return_incomplete_when_request_is_truncated() {
        assert_eq!(
            parse_request(&[5, 1, 0, 1, 127, 0]),
            Err(SocksError::Incomplete)
        );
        assert_eq!(parse_request(&[]), Err(SocksError::Incomplete));
    }

    #[test]
    fn should_require_no_auth_method_when_parsing_a_greeting() {
        assert_eq!(parse_greeting(&[5, 1, 0]), Ok(()));
        assert_eq!(parse_greeting(&[5, 2, 2, 0]), Ok(()));
        assert_eq!(
            parse_greeting(&[5, 1, 2]),
            Err(SocksError::NoAcceptableMethod)
        );
        assert_eq!(parse_greeting(&[5, 1]), Err(SocksError::Incomplete));
        assert_eq!(parse_greeting(&[4, 1, 0]), Err(SocksError::Version));
    }

    #[test]
    fn should_log_warn_and_result_when_negotiation_read_fails() {
        use crate::key_loader::log_capture::{capture, run};
        let lines = capture(|| {
            let mut empty = tokio::io::empty();
            assert!(run(super::negotiate(&mut empty)).is_err());
        });
        assert!(
            lines.iter().any(|line| line == "WARN socks_read"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line == "DEBUG socks_negotiate"),
            "{lines:?}"
        );
    }
}
