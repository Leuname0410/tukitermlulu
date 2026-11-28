//! Códigos numéricos estables por módulo (ADR-008).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_format_code_when_module_and_reason_are_given() {
        assert_eq!(
            ErrorCode::new(ErrorModule::AdaptersSftp, 26).to_string(),
            "30826"
        );
        assert_eq!(ErrorCode::new(ErrorModule::AdaptersSftp, 26).value(), 30_826);
    }

    #[test]
    fn should_expose_every_module_when_listing_all() {
        assert_eq!(ErrorModule::ALL.len(), 53);
        assert_eq!(ErrorModule::AdaptersSftp.name(), "adapters::sftp");
    }

    #[test]
    fn should_keep_core_codes_unique_and_in_band() {
        let mut seen = std::collections::HashSet::new();
        for (code, _) in catalog() {
            assert!(seen.insert(code.value()), "código duplicado: {code}");
            assert_eq!(code.value() / 100, code.module() as u32);
        }
    }
}
