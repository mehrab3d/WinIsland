fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::{embed_manifest, manifest::HeapType, new_manifest};
        let manifest = new_manifest("WinIsland.Desktop").heap_type(HeapType::SegmentHeap);
        embed_manifest(manifest).expect("embed Windows DPI manifest");
    }
}
