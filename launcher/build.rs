// Build the same Sench monogram for Explorer, the taskbar and the launcher.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    const N:usize=128;
    let mut rgba=Vec::<u8>::new();
    for y in 0..N {
        for x in 0..N {
            let dx=(x as f32-63.5).abs()-35.;
            let dy=(y as f32-63.5).abs()-35.;
            let alpha=((28.-dx.max(0.).hypot(dy.max(0.))).clamp(0.,1.)*255.) as u8;
            let u=x as i32+(y as i32-64)/5;
            let bar=match y {
                26..=40 => (33..=93).contains(&u),
                41..=55 => (33..=48).contains(&u),
                56..=71 => (33..=94).contains(&u),
                72..=86 => (79..=94).contains(&u),
                87..=101 => (34..=94).contains(&u),
                _=>false,
            };
            let gradient=(x+y)/2;
            let color=if bar {[255,255,255,255]} else {
                [78+gradient as u8,47+(127-gradient) as u8/2,240,alpha]
            };
            rgba.extend(color);
        }
    }
    std::fs::write(out.join("sench.rgba"),&rgba).unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref()!=Ok("windows"){return;}
    let mut ico=vec![0u8,0,1,0,1,0,128,128,0,0,1,0,32,0];
    for n in [40u32+65536+2048,22,40,128,256,0x00200001,0,65536,0,0,0,0] {
        ico.extend(n.to_le_bytes());
    }
    for line in rgba.chunks_exact(N*4).rev() {
        for px in line.chunks_exact(4) {ico.extend([px[2],px[1],px[0],px[3]]);}
    }
    ico.resize(ico.len()+2048,0);
    let path=out.join("sench.ico");
    std::fs::write(&path,ico).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName","Sench MP")
        .set("FileDescription","Sench MP Launcher")
        .set("LegalCopyright","GPL-3.0-or-later")
        .compile().expect("Sench MP Windows resources");
}
