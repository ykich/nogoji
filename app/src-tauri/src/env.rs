//! On/off switches read from environment variables (testing aids).

/// True only for `1` or `true` (any case, surrounding spaces ignored).
pub fn flag(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        value == "1" || value.eq_ignore_ascii_case("true")
    })
}

/// [`flag`] applied to the environment variable `name`.
pub fn flag_set(name: &str) -> bool {
    flag(std::env::var(name).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_values_turn_a_flag_on() {
        for value in ["1", "true", " TRUE "] {
            assert!(flag(Some(value)), "{value}");
        }
        for value in ["", "0", "false", "yes please"] {
            assert!(!flag(Some(value)), "{value}");
        }
        assert!(!flag(None));
    }
}
