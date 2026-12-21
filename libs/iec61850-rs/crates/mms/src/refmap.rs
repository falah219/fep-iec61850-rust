//! Mapping between MMS item identifiers and IEC 61850 object references.
//!
//! Ported from `pkg/mms/refmap.go`.

use crate::pdu::ObjectName;

/// Converts an MMS item identifier `LN$FC$DO$DA1$DA2` to the model
/// object-reference tail `LN.DO.DA1.DA2`, dropping the functional constraint
/// token, which is the second segment (Go `itemToModelPath`).
pub fn item_to_model_path(item: &str) -> String {
    let parts: Vec<&str> = item.split('$').collect();
    if parts.len() < 2 {
        return item.to_string();
    }
    let ln = parts[0];
    // parts[1] is the FC (e.g. MX, ST, CO); the rest is DO[.DA...].
    let rest = &parts[2..];
    if rest.is_empty() {
        return ln.to_string();
    }
    format!("{ln}.{}", rest.join("."))
}

/// Converts an MMS object name to a model reference `Domain/LN.DO.DA...`
/// (Go `objectNameToRef`).
pub fn object_name_to_ref(n: &ObjectName) -> String {
    format!("{}/{}", n.domain, item_to_model_path(&n.item))
}

/// Returns the functional constraint of an MMS item identifier, when it has
/// one.
///
/// The Go code had no counterpart; the server needed the FC and re-split the
/// item each time.
pub fn item_fc(item: &str) -> Option<&str> {
    let mut parts = item.split('$');
    let _ln = parts.next()?;
    let fc = parts.next()?;
    if fc.is_empty() {
        None
    } else {
        Some(fc)
    }
}

/// Builds an MMS item identifier from its parts.
pub fn model_path_to_item(ln: &str, fc: &str, tail: &str) -> String {
    if tail.is_empty() {
        return format!("{ln}${fc}");
    }
    format!("{ln}${fc}${}", tail.replace('.', "$"))
}

/// Guesses the functional constraint token for an item path so responses and
/// browsing can present standards-shaped names (Go `guessFC`).
///
/// It is a best-effort mapping from the data object and attribute names.
pub fn guess_fc(data_object: &str, data_attribute: &str) -> &'static str {
    if data_attribute == "stVal"
        || data_attribute == "q"
        || data_attribute == "t"
        || data_object == "Pos"
        || data_object == "Health"
    {
        "ST"
    } else if data_attribute.starts_with("mag")
        || data_attribute == "cVal"
        || data_attribute == "instMag"
    {
        "MX"
    } else if data_attribute == "ctlVal" || data_object == "Oper" {
        "CO"
    } else {
        "ST"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_to_path_drops_the_fc() {
        assert_eq!(item_to_model_path("MMXU1$MX$PhV$mag$f"), "MMXU1.PhV.mag.f");
        assert_eq!(item_to_model_path("XCBR1$ST$Pos$stVal"), "XCBR1.Pos.stVal");
        assert_eq!(item_to_model_path("XCBR1$ST$Pos"), "XCBR1.Pos");
        // An item with only LN and FC resolves to the LN.
        assert_eq!(item_to_model_path("LLN0$ST"), "LLN0");
        // Too few segments pass through unchanged.
        assert_eq!(item_to_model_path("LLN0"), "LLN0");
        assert_eq!(item_to_model_path(""), "");
    }

    #[test]
    fn object_name_to_reference() {
        let n = ObjectName::new("IED1SENSORS", "MMXU1$MX$PhV$mag$f");
        assert_eq!(object_name_to_ref(&n), "IED1SENSORS/MMXU1.PhV.mag.f");
    }

    #[test]
    fn item_fc_extraction() {
        assert_eq!(item_fc("MMXU1$MX$PhV$mag$f"), Some("MX"));
        assert_eq!(item_fc("LLN0$BR$brcb01"), Some("BR"));
        assert_eq!(item_fc("LLN0"), None);
        assert_eq!(item_fc("LLN0$"), None);
    }

    #[test]
    fn item_round_trip() {
        for (ln, fc, tail) in [
            ("MMXU1", "MX", "PhV.mag.f"),
            ("XCBR1", "ST", "Pos.stVal"),
            ("LLN0", "BR", "brcb01"),
            ("LLN0", "ST", ""),
        ] {
            let item = model_path_to_item(ln, fc, tail);
            assert_eq!(item_fc(&item), Some(fc));
            let path = item_to_model_path(&item);
            let want = if tail.is_empty() {
                ln.to_string()
            } else {
                format!("{ln}.{tail}")
            };
            assert_eq!(path, want, "round-trip of {item}");
        }
    }

    #[test]
    fn fc_guesses() {
        assert_eq!(guess_fc("Pos", "stVal"), "ST");
        assert_eq!(guess_fc("Pos", "anything"), "ST");
        assert_eq!(guess_fc("Health", "x"), "ST");
        assert_eq!(guess_fc("A", "mag"), "MX");
        assert_eq!(guess_fc("A", "cVal"), "MX");
        assert_eq!(guess_fc("A", "instMag"), "MX");
        assert_eq!(guess_fc("Oper", "x"), "CO");
        assert_eq!(guess_fc("X", "ctlVal"), "CO");
        // The default is ST, as in Go.
        assert_eq!(guess_fc("Something", "else"), "ST");
    }
}
