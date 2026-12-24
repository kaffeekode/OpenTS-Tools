//! "Add WheelSlip to Steam Loco". Behaviour not verified against a real RailWorks run. What is done to the XML:
//! * `a = InStr(xml, "<Animation")`;
//! * `InStr(a, xml, "<Powered")`:
//!   - absent: `ax = InStr(a, xml, "<Axle>")`; the XML becomes
//!     `Left(xml, ax-1) & "<Powered d:type=""cDeltaString"">eFalse</Powered>" & vbCrLf & vbTab x3 & Mid(xml, ax)`
//!     (i.e. an unpowered flag is inserted in front of the first `<Axle>` after the animation);
//!   - present: the text of that `<Powered>` becomes `eFalse` (an assumption about the element setter).
//! * The selected path is expected to contain "Bogie" and "Front"; the confirmation prompt when "Front" is missing is not
//!   modelled. After the edit: serz -> `.bin` overwrites the source (this wrapper keeps a `.bak`), `BluePrints.pak` is deleted.
//! The actual semantics of the change (an axle `Powered=eFalse`) could not be linked to wheel slip; treat as unverified.
use std::path::Path;

use crate::editor::{open_document, save_document};
use crate::error::Result;

const POWERED: &str = "<Powered d:type=\"cDeltaString\">eFalse</Powered>";

/// `None` when there is no `<Animation`, or no `<Axle>` after it while `<Powered` is absent (it would be an error otherwise).
pub fn slip_xml(xml: &str) -> Option<String> {
    let a = xml.find("<Animation")?;
    if let Some(rel) = xml[a..].find("<Powered") {
        let p = a + rel;
        let gt = xml[p..].find('>')? + p + 1;
        if xml.as_bytes()[gt - 2] == b'/' {
            return None;
        }
        let end = xml[gt..].find('<')? + gt;
        return Some(format!("{}eFalse{}", &xml[..gt], &xml[end..]));
    }
    let ax = a + xml[a..].find("<Axle>")?;
    Some(format!("{}{}\r\n\t\t\t{}", &xml[..ax], POWERED, &xml[ax..]))
}

pub fn slip_file(bin: &Path, serz: &Path, work: &Path) -> Result<()> {
    let xml = open_document(bin, serz, work)?;
    let out = slip_xml(&xml).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "kein <Animation>/<Axle> im Blueprint"))?;
    let bak = bin.with_extension("bak");
    if !bak.exists() {
        std::fs::copy(bin, &bak)?;
    }
    save_document(bin, &out, serz, work)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_powered_before_axle() {
        let x = "<a><Animation><Axle>1</Axle></Animation></a>";
        let y = slip_xml(x).unwrap();
        assert!(y.contains("<Powered d:type=\"cDeltaString\">eFalse</Powered>\r\n\t\t\t<Axle>"));
    }

    #[test]
    fn sets_existing_powered() {
        let y = slip_xml("<a><Animation/><Powered d:type=\"cDeltaString\">eTrue</Powered></a>").unwrap();
        assert!(y.contains(">eFalse</Powered>") && !y.contains("eTrue"));
        assert!(slip_xml("<a/>").is_none());
    }
}
