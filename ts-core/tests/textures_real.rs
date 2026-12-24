//! Real-file round trip .TgPcDx -> .dds -> .TgPcDx. Skipped when RailWorks is not installed.
use std::path::PathBuf;
use std::process::Command;
use ts_core::textures::{dds_to_mips, dds_to_tgpcdx, mips_from_xml, tgpcdx_to_dds};

#[test]
fn tgpcdx_dds_round_trip_keeps_all_pixels() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let serz = rw.join("serz64.exe");
    let tex = rw
        .join("Assets")
        .join("103Tf")
        .join("RB 31521 nach Altenburg Hbf")
        .join("textures")
        .join("ALTERB31521KMdxr.TgPcDx");
    if !serz.is_file() || !tex.is_file() {
        eprintln!("skipped: RailWorks sample missing");
        return;
    }
    let dir = std::env::temp_dir().join("ts-tools-tex-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let work = dir.join("w");

    let dds = dir.join("a.dds");
    let n = tgpcdx_to_dds(&tex, &dds, &serz, &work).unwrap();
    assert_eq!(n, 8);
    let mips = dds_to_mips(&std::fs::read(&dds).unwrap()).unwrap();
    assert_eq!((mips[0].width, mips[0].height, mips[0].data.len()), (512, 512, 131072));

    let back = dir.join("b.TgPcDx");
    assert_eq!(dds_to_tgpcdx(&dds, &tex, &back, &serz, &work).unwrap(), 8);

    // Convert the result back to XML and compare every mip with the source file's.
    let to_xml = |src: &PathBuf, name: &str| {
        let out = dir.join(name);
        let st = Command::new(&serz).arg(src).arg(format!("/xml:{}", out.display())).output().unwrap();
        eprintln!("{} -> {}", String::from_utf8_lossy(&st.stdout), String::from_utf8_lossy(&st.stderr));
        assert!(st.status.success());
        mips_from_xml(&String::from_utf8_lossy(&std::fs::read(&out).unwrap())).unwrap()
    };
    assert_eq!(to_xml(&tex, "orig.xml"), to_xml(&back, "back.xml"));
}
