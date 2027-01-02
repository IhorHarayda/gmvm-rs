#![cfg(feature = "gpu")]

use std::collections::BTreeMap;
use std::path::PathBuf;

use gmvm::archive::Archive;
use gmvm::shader_transpiler::{RawShaderSource, transpile_gm_shader};

#[test]
#[ignore]
fn validate_all_deltarune_shaders_with_wgpu() {
    let base = std::env::var("GMVM_TEST_DELTARUNE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/igor/Завантажене/deltacompile/DELTARUNEorig"));
    if !base.exists() {
        return;
    }

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: true,
        ..Default::default()
    }))
    .or_else(|_| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }))
    })
    .expect("wgpu adapter");
    eprintln!("Using wgpu adapter: {:?}", adapter.get_info());
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("gmvm-shader-validate"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
        ..Default::default()
    }))
    .expect("wgpu device");

    let mut shaders: BTreeMap<String, RawShaderSource> = BTreeMap::new();
    for rel in [
        "data.win",
        "chapter1_windows/data.win",
        "chapter2_windows/data.win",
        "chapter3_windows/data.win",
        "chapter4_windows/data.win",
        "chapter5_windows/data.win",
    ] {
        let p = base.join(rel);
        if !p.exists() {
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        let archive = Archive::parse(&bytes).unwrap();
        for ptr in archive.list(b"SHDR").unwrap_or_default() {
            let Ok(mut cur) = archive.at(b"SHDR", ptr) else {
                continue;
            };
            let Ok(nptr) = cur.pointer() else { continue };
            let Ok(name) = archive.string(nptr) else {
                continue;
            };
            let kind = cur.uint().unwrap_or(0);
            let mut read_s = || {
                cur.pointer()
                    .ok()
                    .filter(|&p| p != 0)
                    .and_then(|p| archive.string(p).ok())
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            };
            let src = RawShaderSource {
                name: name.to_string(),
                kind,
                glsl_es_vertex: read_s(),
                glsl_es_fragment: read_s(),
                glsl_vertex: read_s(),
                glsl_fragment: read_s(),
            };
            shaders.insert(name.to_string(), src);
        }
    }

    let mut passed = 0usize;
    let mut failed = Vec::new();
    for (name, raw) in &shaders {
        let (Some(vs), Some(fs)) = (raw.best_vertex(), raw.best_fragment()) else {
            continue;
        };
        match transpile_gm_shader(name, vs, fs) {
            Ok(tr) => {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let _m = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(name),
                    source: wgpu::ShaderSource::Wgsl(tr.wgsl.as_str().into()),
                });
                if let Some(err) = pollster::block_on(scope.pop()) {
                    failed.push((name.clone(), format!("{err}")));
                } else {
                    passed += 1;
                }
            }
            Err(e) => {
                failed.push((name.clone(), format!("transpile err: {e}")));
            }
        }
    }
    eprintln!(
        "\n=== DELTARUNE WGSL validation: {passed}/{} passed, {} failed ===",
        passed + failed.len(),
        failed.len()
    );
    for (name, err) in failed.iter() {
        let short = err.lines().take(6).collect::<Vec<_>>().join(" | ");
        eprintln!("  FAIL {name}: {short}");
    }
    assert!(
        failed.is_empty(),
        "{} shaders failed WGSL validation",
        failed.len()
    );
}
