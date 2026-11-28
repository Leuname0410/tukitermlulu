//! Pruebas de la negociación SOCKS5 mínima (RFC 1928) para túneles dinámicos.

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
        let domain = request(3, &[11, b'e', b'x', b'a', b'm', b'p', b'l', b'e', b'.', b'c', b'o', b'm'], 22);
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
}
