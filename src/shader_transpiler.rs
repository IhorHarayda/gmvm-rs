//! Automatic GameMaker GLSL ES -> WGSL shader transpiler.
//!
//! Parses GLSL ES 1.00 / 3.00 vertex and fragment shaders stored in GameMaker `SHDR` chunks,
//! extracts user uniforms and custom `sampler2D` bindings with std140-compatible byte offsets,
//! and emits self-contained WGSL ready for `wgpu::Device::create_shader_module`.

#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use std::collections::{HashMap, HashSet};

/// Kind of a reflected user uniform variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UniformType {
    Float,
    Vec2,
    Vec3,
    Vec4,
    Int,
    IVec2,
    IVec3,
    IVec4,
    Mat2,
    Mat3,
    Mat4,
}

impl UniformType {
    pub fn from_glsl(ty: &str) -> Option<Self> {
        match ty {
            "float" => Some(Self::Float),
            "vec2" => Some(Self::Vec2),
            "vec3" => Some(Self::Vec3),
            "vec4" => Some(Self::Vec4),
            "int" | "uint" | "bool" => Some(Self::Int),
            "ivec2" | "uvec2" | "bvec2" => Some(Self::IVec2),
            "ivec3" | "uvec3" | "bvec3" => Some(Self::IVec3),
            "ivec4" | "uvec4" | "bvec4" => Some(Self::IVec4),
            "mat2" => Some(Self::Mat2),
            "mat3" => Some(Self::Mat3),
            "mat4" => Some(Self::Mat4),
            _ => None,
        }
    }

    pub fn wgsl_type(self) -> &'static str {
        match self {
            Self::Float => "f32",
            Self::Vec2 => "vec2<f32>",
            Self::Vec3 => "vec3<f32>",
            Self::Vec4 => "vec4<f32>",
            Self::Int => "i32",
            Self::IVec2 => "vec2<i32>",
            Self::IVec3 => "vec3<i32>",
            Self::IVec4 => "vec4<i32>",
            Self::Mat2 => "mat2x2<f32>",
            Self::Mat3 => "mat3x3<f32>",
            Self::Mat4 => "mat4x4<f32>",
        }
    }

    /// Alignment in WGSL uniform address space (bytes).
    pub fn align(self) -> usize {
        match self {
            Self::Float | Self::Int => 4,
            Self::Vec2 | Self::IVec2 | Self::Mat2 => 8,
            Self::Vec3 | Self::Vec4 | Self::IVec3 | Self::IVec4 | Self::Mat3 | Self::Mat4 => 16,
        }
    }

    /// Size in bytes in WGSL uniform address space.
    pub fn size(self) -> usize {
        match self {
            Self::Float | Self::Int => 4,
            Self::Vec2 | Self::IVec2 => 8,
            Self::Vec3 | Self::IVec3 => 12,
            Self::Vec4 | Self::IVec4 => 16,
            Self::Mat2 => 16,
            Self::Mat3 => 48, // 3 columns of vec3 aligned to 16
            Self::Mat4 => 64,
        }
    }

    pub fn float_count(self) -> usize {
        match self {
            Self::Float | Self::Int => 1,
            Self::Vec2 | Self::IVec2 => 2,
            Self::Vec3 | Self::IVec3 => 3,
            Self::Vec4 | Self::IVec4 => 4,
            Self::Mat2 => 4,
            Self::Mat3 => 9,
            Self::Mat4 => 16,
        }
    }
}

/// Reflected uniform field in the packed `GmUserUniforms` buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UniformField {
    pub name: String,
    pub ty: UniformType,
    pub array_len: Option<usize>,
    pub offset: usize,
    pub size: usize,
}

/// Reflected `sampler2D` binding (excluding `gm_BaseTexture`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamplerBinding {
    pub name: String,
    pub tex_binding: u32,
    pub sampler_binding: u32,
}

/// Result of transpiling a GameMaker shader pair (vertex + fragment) to WGSL.
#[derive(Clone, Debug)]
pub struct TranspiledShader {
    pub name: String,
    pub wgsl: String,
    pub uniforms: Vec<UniformField>,
    pub uniform_buffer_size: usize,
    pub samplers: Vec<SamplerBinding>,
    pub warnings: Vec<String>,
}

/// Raw shader source strings extracted from a GameMaker `SHDR` chunk.
#[derive(Clone, Debug, Default)]
pub struct RawShaderSource {
    pub name: String,
    pub kind: u32,
    pub glsl_es_vertex: String,
    pub glsl_es_fragment: String,
    pub glsl_vertex: String,
    pub glsl_fragment: String,
}

impl RawShaderSource {
    pub fn best_vertex(&self) -> Option<&str> {
        if !self.glsl_es_vertex.trim().is_empty() {
            Some(&self.glsl_es_vertex)
        } else if !self.glsl_vertex.trim().is_empty() {
            Some(&self.glsl_vertex)
        } else {
            None
        }
    }

    pub fn best_fragment(&self) -> Option<&str> {
        if !self.glsl_es_fragment.trim().is_empty() {
            Some(&self.glsl_es_fragment)
        } else if !self.glsl_fragment.trim().is_empty() {
            Some(&self.glsl_fragment)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug)]
struct VaryingDecl {
    name: String,
    ty: String,
    location: u32,
}

#[derive(Clone, Debug)]
struct UniformDecl {
    name: String,
    ty: String,
    array_len: Option<usize>,
}

/// Transpiles a GameMaker GLSL ES vertex + fragment shader pair into a single WGSL module.
pub fn transpile_gm_shader(
    name: &str,
    vertex_glsl: &str,
    fragment_glsl: &str,
) -> Result<TranspiledShader, String> {
    let mut warnings = Vec::new();
    let v_pre = preprocess_glsl(vertex_glsl);
    let f_pre = preprocess_glsl(fragment_glsl);

    let v_parsed = parse_stage(&v_pre, Stage::Vertex, &mut warnings);
    let f_parsed = parse_stage(&f_pre, Stage::Fragment, &mut warnings);

    // Collect varyings (union of vertex outputs and fragment inputs, preserving order).
    let mut varyings: Vec<VaryingDecl> = Vec::new();
    let mut seen_varying: HashMap<String, usize> = HashMap::new();
    for (vname, vty) in v_parsed
        .varyings
        .iter()
        .chain(f_parsed.varyings.iter())
    {
        if !seen_varying.contains_key(vname) {
            let loc = varyings.len() as u32;
            seen_varying.insert(vname.clone(), varyings.len());
            varyings.push(VaryingDecl {
                name: vname.clone(),
                ty: map_glsl_type(vty),
                location: loc,
            });
        }
    }
    if varyings.is_empty() {
        varyings.push(VaryingDecl {
            name: "v_vTexcoord".into(),
            ty: "vec2<f32>".into(),
            location: 0,
        });
        varyings.push(VaryingDecl {
            name: "v_vColour".into(),
            ty: "vec4<f32>".into(),
            location: 1,
        });
    }

    // Collect user uniforms and samplers (deduplicated across stages).
    let mut raw_uniforms: Vec<UniformDecl> = Vec::new();
    let mut seen_uniform: HashMap<String, usize> = HashMap::new();
    let mut samplers: Vec<SamplerBinding> = Vec::new();
    let mut seen_sampler: HashMap<String, usize> = HashMap::new();

    for u in v_parsed.uniforms.iter().chain(f_parsed.uniforms.iter()) {
        if is_gm_builtin_uniform(&u.name) {
            continue;
        }
        if u.ty == "sampler2D" {
            if !seen_sampler.contains_key(&u.name) {
                let idx = samplers.len() as u32;
                seen_sampler.insert(u.name.clone(), samplers.len());
                samplers.push(SamplerBinding {
                    name: u.name.clone(),
                    tex_binding: idx * 2,
                    sampler_binding: idx * 2 + 1,
                });
            }
            continue;
        }
        if !seen_uniform.contains_key(&u.name) {
            seen_uniform.insert(u.name.clone(), raw_uniforms.len());
            raw_uniforms.push(u.clone());
        }
    }

    // Pack user uniforms into std140/WGSL uniform layout.
    let mut uniform_fields = Vec::new();
    let mut offset = 0usize;
    for u in &raw_uniforms {
        let Some(ty) = UniformType::from_glsl(&u.ty) else {
            warnings.push(format!("unsupported uniform type `{}` for `{}`", u.ty, u.name));
            continue;
        };
        let (align, size) = if let Some(len) = u.array_len {
            // In WGSL uniform address space, array elements must be 16-byte aligned.
            let elem_stride = align_up(ty.size(), 16);
            (16, elem_stride * len.max(1))
        } else {
            (ty.align(), ty.size())
        };
        offset = align_up(offset, align);
        uniform_fields.push(UniformField {
            name: u.name.clone(),
            ty,
            array_len: u.array_len,
            offset,
            size,
        });
        offset += size;
    }
    let uniform_buffer_size = align_up(offset.max(16), 16);

    // Emit WGSL module.
    let mut wgsl = String::with_capacity(4096);
    wgsl.push_str("// Auto-transpiled from GameMaker GLSL ES by gmvm shader_transpiler\n");
    wgsl.push_str("const MATRIX_VIEW: i32 = 0;\n");
    wgsl.push_str("const MATRIX_PROJECTION: i32 = 1;\n");
    wgsl.push_str("const MATRIX_WORLD: i32 = 2;\n");
    wgsl.push_str("const MATRIX_WORLD_VIEW: i32 = 3;\n");
    wgsl.push_str("const MATRIX_WORLD_VIEW_PROJECTION: i32 = 4;\n\n");

    wgsl.push_str(
        r#"struct GmBuiltins {
    gm_Matrices: array<mat4x4<f32>, 5>,
    gm_FogColour: vec4<f32>,
    gm_FogParams: vec4<f32>, // x=enabled, y=start, z=rcp_range, w=alpha_ref
    gm_AlphaTest: vec4<f32>, // x=enabled, y=alpha_ref, z=0, w=0
};
@group(0) @binding(0) var<uniform> gm_builtin: GmBuiltins;
"#,
    );

    // User uniform struct (always bound at @group(0) @binding(1) for uniform layout consistency).
    wgsl.push_str("struct GmUserUniforms {\n");
    if uniform_fields.is_empty() {
        wgsl.push_str("    _gm_dummy: vec4<f32>,\n");
    } else {
        for f in &uniform_fields {
            if let Some(len) = f.array_len {
                // WGSL uniform array elements must have 16-byte stride; pack scalars/vec2/vec3 into vec4 if needed.
                let elem_ty = match f.ty {
                    UniformType::Float | UniformType::Vec2 | UniformType::Vec3 => "vec4<f32>",
                    UniformType::Int | UniformType::IVec2 | UniformType::IVec3 => "vec4<i32>",
                    other => other.wgsl_type(),
                };
                wgsl.push_str(&format!("    {}: array<{}, {}>,\n", f.name, elem_ty, len.max(1)));
            } else {
                wgsl.push_str(&format!("    {}: {},\n", f.name, f.ty.wgsl_type()));
            }
        }
    }
    wgsl.push_str("};\n@group(0) @binding(1) var<uniform> gm_user: GmUserUniforms;\n\n");

    // Base texture + sampler.
    wgsl.push_str("@group(1) @binding(0) var gm_BaseTexture: texture_2d<f32>;\n");
    wgsl.push_str("@group(1) @binding(1) var gm_BaseSampler: sampler;\n");

    // Extra custom samplers.
    for s in &samplers {
        wgsl.push_str(&format!(
            "@group(2) @binding({}) var {}: texture_2d<f32>;\n@group(2) @binding({}) var {}_sampler: sampler;\n",
            s.tex_binding, s.name, s.sampler_binding, s.name
        ));
    }
    wgsl.push('\n');

    // Helper functions for GLSL semantics & GameMaker built-in shader helpers.
    wgsl.push_str(
        r#"fn gm_mod_f(x: f32, y: f32) -> f32 { return x - y * floor(x / y); }
fn gm_mod_v2(x: vec2<f32>, y: vec2<f32>) -> vec2<f32> { return x - y * floor(x / y); }
fn gm_mod_v3(x: vec3<f32>, y: vec3<f32>) -> vec3<f32> { return x - y * floor(x / y); }
fn gm_mod_v4(x: vec4<f32>, y: vec4<f32>) -> vec4<f32> { return x - y * floor(x / y); }

fn CalcFogFactor(pos: vec4<f32>) -> f32 {
    if (gm_builtin.gm_FogParams.x > 0.5) {
        let viewpos = gm_builtin.gm_Matrices[MATRIX_WORLD_VIEW] * pos;
        return (viewpos.z - gm_builtin.gm_FogParams.y) * gm_builtin.gm_FogParams.z;
    }
    return 0.0;
}

fn DoAlphaTest(SrcColour: vec4<f32>) {
    if (gm_builtin.gm_AlphaTest.x > 0.5) {
        if (SrcColour.a <= gm_builtin.gm_AlphaTest.y) {
            discard;
        }
    }
}

fn gm_DoFog(SrcColour: vec4<f32>, fogval: f32) -> vec4<f32> {
    if (gm_builtin.gm_FogParams.x > 0.5) {
        return mix(SrcColour, gm_builtin.gm_FogColour, clamp(fogval, 0.0, 1.0));
    }
    return SrcColour;
}

fn DoDirLight(ws_normal: vec3<f32>, dir: vec4<f32>, diffusecol: vec4<f32>) -> vec4<f32> {
    let d = max(0.0, min(dot(ws_normal, dir.xyz), dir.w));
    return d * diffusecol;
}

fn DoPointLight(ws_pos: vec3<f32>, ws_normal: vec3<f32>, posrange: vec4<f32>, diffusecol: vec4<f32>) -> vec4<f32> {
    if (posrange.w == 0.0) { return vec4<f32>(0.0); }
    let diff = ws_pos - posrange.xyz;
    let d = length(diff);
    if (d <= 0.0 || d > posrange.w) { return vec4<f32>(0.0); }
    let atten = posrange.w / d;
    let nd = max(0.0, dot(ws_normal, diff / d));
    return nd * atten * diffusecol;
}

fn DoLighting(vertexcolour: vec4<f32>, objectspacepos: vec4<f32>, objectspacenormal: vec3<f32>) -> vec4<f32> {
    return vertexcolour;
}

struct VsIn {
    @location(0) in_Position: vec3<f32>,
    @location(1) in_TextureCoord: vec2<f32>,
    @location(2) in_Colour: vec4<f32>,
    @location(3) in_Normal: vec3<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
"#,
    );
    for v in &varyings {
        wgsl.push_str(&format!("    @location({}) {}: {},\n", v.location, v.name, v.ty));
    }
    wgsl.push_str("};\n\n");

    // Collect identifier rewrite maps for each stage.
    let user_uniform_names: Vec<String> = uniform_fields.iter().map(|u| u.name.clone()).collect();
    let bool_uniforms: HashSet<String> = raw_uniforms
        .iter()
        .filter(|u| u.ty == "bool" && u.array_len.is_none())
        .map(|u| u.name.clone())
        .collect();
    let user_array_scalars: HashMap<String, UniformType> = uniform_fields
        .iter()
        .filter(|u| u.array_len.is_some())
        .map(|u| (u.name.clone(), u.ty))
        .collect();
    let sampler_names: Vec<String> = samplers.iter().map(|s| s.name.clone()).collect();
    let varying_names: Vec<String> = varyings.iter().map(|v| v.name.clone()).collect();

    let mut base_dims: HashMap<String, u8> = HashMap::new();
    for u in &raw_uniforms {
        if let Some(d) = glsl_type_dim(&u.ty) {
            base_dims.insert(u.name.clone(), d);
        }
    }
    for (vname, vty) in v_parsed.varyings.iter().chain(f_parsed.varyings.iter()) {
        if let Some(d) = glsl_type_dim(vty) {
            base_dims.insert(vname.clone(), d);
        }
    }
    base_dims.insert("gl_FragColor".into(), 4);
    base_dims.insert("gl_FragCoord".into(), 4);
    base_dims.insert("gl_Position".into(), 4);
    base_dims.insert("in_Position".into(), 3);
    base_dims.insert("in_Colour".into(), 4);
    base_dims.insert("in_TextureCoord".into(), 2);
    base_dims.insert("in_Normal".into(), 3);

    // Emit vertex helper functions and globals.
    for glob in &v_parsed.globals {
        if let Some((gname, gdim)) = parse_global_dim(glob) {
            base_dims.insert(gname, gdim);
        }
        let translated = translate_global_decl(glob);
        if !translated.is_empty() {
            wgsl.push_str(&translated);
            wgsl.push('\n');
        }
    }
    for func in &v_parsed.helpers {
        let mut ctx = TranspileCtx::new(
            Stage::Vertex,
            &user_uniform_names,
            &bool_uniforms,
            &user_array_scalars,
            &sampler_names,
            &varying_names,
            &base_dims,
        );
        wgsl.push_str(&translate_function(func, &mut ctx));
        wgsl.push('\n');
    }

    // Emit fragment helper functions and globals (deduplicating globals by text).
    for glob in &f_parsed.globals {
        if let Some((gname, gdim)) = parse_global_dim(glob) {
            base_dims.insert(gname, gdim);
        }
        if !v_parsed.globals.contains(glob) {
            let translated = translate_global_decl(glob);
            if !translated.is_empty() {
                wgsl.push_str(&translated);
                wgsl.push('\n');
            }
        }
    }
    for func in &f_parsed.helpers {
        if !v_parsed.helpers.iter().any(|vf| vf.name == func.name) {
            let mut ctx = TranspileCtx::new(
                Stage::Fragment,
                &user_uniform_names,
                &bool_uniforms,
                &user_array_scalars,
                &sampler_names,
                &varying_names,
                &base_dims,
            );
            wgsl.push_str(&translate_function(func, &mut ctx));
            wgsl.push('\n');
        }
    }

    // Emit @vertex fn vs_main.
    wgsl.push_str("@vertex\nfn vs_main(in: VsIn) -> VsOut {\n");
    wgsl.push_str("    var out: VsOut;\n");
    wgsl.push_str("    out.position = vec4<f32>(0.0, 0.0, 0.0, 1.0);\n");
    if let Some(body) = &v_parsed.main_body {
        let mut ctx = TranspileCtx::new(
            Stage::Vertex,
            &user_uniform_names,
            &bool_uniforms,
            &user_array_scalars,
            &sampler_names,
            &varying_names,
            &base_dims,
        );
        let translated = translate_body(body, &mut ctx);
        wgsl.push_str(&translated);
    } else {
        wgsl.push_str("    out.position = gm_builtin.gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4<f32>(in.in_Position, 1.0);\n");
        if varying_names.iter().any(|v| v == "v_vTexcoord") {
            wgsl.push_str("    out.v_vTexcoord = in.in_TextureCoord;\n");
        }
        if varying_names.iter().any(|v| v == "v_vColour") {
            wgsl.push_str("    out.v_vColour = in.in_Colour;\n");
        }
    }
    wgsl.push_str("    return out;\n}\n\n");

    // Emit @fragment fn fs_main.
    wgsl.push_str("@fragment\nfn fs_main(in: VsOut) -> @location(0) vec4<f32> {\n");
    wgsl.push_str("    var gl_FragColor: vec4<f32> = vec4<f32>(0.0, 0.0, 0.0, 0.0);\n");
    if let Some(body) = &f_parsed.main_body {
        let mut ctx = TranspileCtx::new(
            Stage::Fragment,
            &user_uniform_names,
            &bool_uniforms,
            &user_array_scalars,
            &sampler_names,
            &varying_names,
            &base_dims,
        );
        let translated = translate_body(body, &mut ctx);
        wgsl.push_str(&translated);
    } else {
        wgsl.push_str("    gl_FragColor = in.v_vColour * textureSample(gm_BaseTexture, gm_BaseSampler, in.v_vTexcoord);\n");
        wgsl.push_str(
            "    if (gm_builtin.gm_AlphaTest.x > 0.5 && gl_FragColor.a <= gm_builtin.gm_AlphaTest.y) { discard; }\n",
        );
    }
    wgsl.push_str("    return gl_FragColor;\n}\n");

    Ok(TranspiledShader {
        name: name.to_string(),
        wgsl,
        uniforms: uniform_fields,
        uniform_buffer_size,
        samplers,
        warnings,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Vertex,
    Fragment,
}

#[derive(Clone, Debug)]
struct HelperFunc {
    ret_type: String,
    name: String,
    params: String,
    body: String,
}

#[derive(Default)]
struct ParsedStage {
    varyings: Vec<(String, String)>,
    uniforms: Vec<UniformDecl>,
    globals: Vec<String>,
    helpers: Vec<HelperFunc>,
    main_body: Option<String>,
}

fn align_up(value: usize, align: usize) -> usize {
    if align <= 1 {
        value
    } else {
        (value + align - 1) & !(align - 1)
    }
}

fn is_gm_builtin_uniform(name: &str) -> bool {
    matches!(
        name,
        "gm_BaseTexture"
            | "gm_Matrices"
            | "gm_FogColour"
            | "gm_FogStart"
            | "gm_RcpFogRange"
            | "gm_PS_FogEnabled"
            | "gm_VS_FogEnabled"
            | "gm_AlphaTestEnabled"
            | "gm_AlphaRefValue"
            | "gm_Lights_Direction"
            | "gm_Lights_PosRange"
            | "gm_Lights_Colour"
            | "gm_AmbientColour"
            | "gm_LightingEnabled"
            | "gm_RenderStates"
    )
}

fn strip_directive_kw<'a>(rest: &'a str, kw: &str) -> Option<&'a str> {
    let after = rest.strip_prefix(kw)?;
    if after.starts_with(char::is_whitespace) {
        Some(after)
    } else {
        None
    }
}

/// Strips comments and handles simple `#define` and `#ifdef`/`#ifndef`/`#else`/`#endif`.
fn preprocess_glsl(src: &str) -> String {
    let stripped = strip_comments(src);
    let mut defines: HashMap<String, String> = HashMap::new();
    // Pre-define GLSL ES standard macros and strip precision macros.
    defines.insert("_YY_GLSLES_".into(), "1".into());
    defines.insert("LOWPREC".into(), String::new());
    let mut out = String::with_capacity(stripped.len());
    let mut active_stack: Vec<bool> = Vec::new();

    for raw_line in stripped.lines() {
        let line = raw_line.trim();
        if line.starts_with('#') {
            let rest = line[1..].trim();
            if let Some(after) = rest.strip_prefix("ifdef ") {
                let sym = after.trim();
                let cond = defines.contains_key(sym);
                active_stack.push(cond);
            } else if let Some(after) = rest.strip_prefix("ifndef ") {
                let sym = after.trim();
                let cond = !defines.contains_key(sym);
                active_stack.push(cond);
            } else if let Some(after) = rest.strip_prefix("if ") {
                let expr = after.trim();
                let cond = expr != "0" && expr != "false";
                active_stack.push(cond);
            } else if rest.starts_with("else") {
                if let Some(last) = active_stack.last_mut() {
                    *last = !*last;
                }
            } else if rest.starts_with("endif") {
                active_stack.pop();
            } else if active_stack.iter().all(|&b| b) {
                if let Some(after) = strip_directive_kw(rest, "define") {
                    let after = after.trim();
                    let split_at = after.find(|c: char| c.is_whitespace());
                    let (key, val) = match split_at {
                        Some(idx) => (&after[..idx], after[idx..].trim()),
                        None => (after, "1"),
                    };
                    if !key.is_empty()
                        && !key.contains('(')
                        && !matches!(
                            key,
                            "LOWPREC"
                                | "MATRIX_VIEW"
                                | "MATRIX_PROJECTION"
                                | "MATRIX_WORLD"
                                | "MATRIX_WORLD_VIEW"
                                | "MATRIX_WORLD_VIEW_PROJECTION"
                                | "MATRICES_MAX"
                        )
                    {
                        defines.insert(key.to_string(), val.to_string());
                    }
                }
                // Drop #version, #extension, #pragma, etc.
            }
            continue;
        }
        if !active_stack.iter().all(|&b| b) {
            continue;
        }
        if line.starts_with("precision ") {
            continue;
        }
        let mut expanded = raw_line.to_string();
        for _ in 0..4 {
            let mut changed = false;
            for (k, v) in &defines {
                if expanded.contains(k.as_str()) {
                    let next = replace_ident(&expanded, k, v);
                    if next != expanded {
                        expanded = next;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        // Strip standalone GLSL precision qualifiers (`lowp`, `mediump`, `highp`).
        for pq in ["lowp", "mediump", "highp"] {
            if expanded.contains(pq) {
                expanded = replace_ident(&expanded, pq, "");
            }
        }
        out.push_str(&expanded);
        out.push('\n');
    }
    out
}

fn strip_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn parse_stage(src: &str, stage: Stage, warnings: &mut Vec<String>) -> ParsedStage {
    let mut parsed = ParsedStage::default();
    let bytes = src.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        let start = i;
        // Scan until ';' or '{' at top level.
        let mut paren_depth = 0i32;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => paren_depth += 1,
                b')' => paren_depth -= 1,
                b';' if paren_depth == 0 => {
                    let decl = src[start..i].trim();
                    i += 1;
                    handle_top_decl(decl, stage, &mut parsed);
                    break;
                }
                b'{' if paren_depth == 0 => {
                    let header = src[start..i].trim();
                    let body_start = i + 1;
                    let mut brace_depth = 1i32;
                    i += 1;
                    while i < bytes.len() && brace_depth > 0 {
                        match bytes[i] {
                            b'{' => brace_depth += 1,
                            b'}' => brace_depth -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                    let body_end = i.saturating_sub(1);
                    let body = src[body_start..body_end].to_string();
                    handle_function(header, body, &mut parsed, warnings);
                    break;
                }
                _ => {}
            }
            i += 1;
        }
    }

    parsed
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn handle_top_decl(decl: &str, stage: Stage, parsed: &mut ParsedStage) {
    let decl = strip_layout_qualifier(decl).trim();
    if decl.is_empty() {
        return;
    }
    let tokens: Vec<&str> = decl.split_whitespace().collect();
    if tokens.len() < 2 {
        return;
    }
    let first = tokens[0];
    match first {
        "attribute" => {
            // Standard GM vertex attributes are bound via VsIn.
        }
        "in" if stage == Stage::Vertex => {}
        "varying" => {
            parse_var_list(&tokens[1..], |ty, name, _| {
                parsed.varyings.push((name, ty));
            });
        }
        "out" if stage == Stage::Vertex => {
            parse_var_list(&tokens[1..], |ty, name, _| {
                parsed.varyings.push((name, ty));
            });
        }
        "in" if stage == Stage::Fragment => {
            parse_var_list(&tokens[1..], |ty, name, _| {
                parsed.varyings.push((name, ty));
            });
        }
        "out" if stage == Stage::Fragment => {}
        "uniform" => {
            parse_var_list(&tokens[1..], |ty, name, arr| {
                parsed.uniforms.push(UniformDecl {
                    name,
                    ty,
                    array_len: arr,
                });
            });
        }
        _ => {
            parsed.globals.push(decl.to_string());
        }
    }
}

fn strip_layout_qualifier(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("layout") {
        if let Some(close) = rest.find(')') {
            return rest[close + 1..].trim();
        }
    }
    trimmed
}

fn parse_var_list<F: FnMut(String, String, Option<usize>)>(tokens: &[&str], mut cb: F) {
    let mut idx = 0;
    while idx < tokens.len()
        && matches!(
            tokens[idx],
            "lowp" | "mediump" | "highp" | "flat" | "smooth" | "noperspective" | "invariant"
        )
    {
        idx += 1;
    }
    if idx + 1 >= tokens.len() {
        return;
    }
    let ty = tokens[idx].to_string();
    let rest = tokens[idx + 1..].join(" ");
    for part in rest.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let name_part = part.split('=').next().unwrap_or(part).trim();
        if let Some(bracket) = name_part.find('[') {
            let name = name_part[..bracket].trim().to_string();
            let end = name_part.find(']').unwrap_or(name_part.len());
            let len = name_part[bracket + 1..end].trim().parse::<usize>().ok();
            if !name.is_empty() {
                cb(ty.clone(), name, len);
            }
        } else if !name_part.is_empty() {
            cb(ty.clone(), name_part.to_string(), None);
        }
    }
}

fn handle_function(
    header: &str,
    body: String,
    parsed: &mut ParsedStage,
    warnings: &mut Vec<String>,
) {
    let Some(open) = header.find('(') else {
        warnings.push(format!("ignored top-level block: {header}"));
        return;
    };
    let close = header.rfind(')').unwrap_or(header.len());
    let before = header[..open].trim();
    let params = header[open + 1..close].trim().to_string();
    let parts: Vec<&str> = before.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let name = parts.last().unwrap().to_string();
    let ret_type = parts[..parts.len() - 1].join(" ");
    if name == "main" {
        parsed.main_body = Some(body);
    } else if matches!(
        name.as_str(),
        "CalcFogFactor" | "DoDirLight" | "DoPointLight" | "DoLighting" | "DoAlphaTest" | "DoFog"
    ) {
        // Built-in GM boilerplate helpers are emitted directly as native WGSL.
    } else {
        parsed.helpers.push(HelperFunc {
            ret_type,
            name,
            params,
            body,
        });
    }
}

fn map_glsl_type(ty: &str) -> String {
    match ty.trim() {
        "void" => "void".into(),
        "float" => "f32".into(),
        "int" => "i32".into(),
        "uint" => "u32".into(),
        "bool" => "bool".into(),
        "vec2" => "vec2<f32>".into(),
        "vec3" => "vec3<f32>".into(),
        "vec4" => "vec4<f32>".into(),
        "ivec2" => "vec2<i32>".into(),
        "ivec3" => "vec3<i32>".into(),
        "ivec4" => "vec4<i32>".into(),
        "uvec2" => "vec2<u32>".into(),
        "uvec3" => "vec3<u32>".into(),
        "uvec4" => "vec4<u32>".into(),
        "bvec2" => "vec2<bool>".into(),
        "bvec3" => "vec3<bool>".into(),
        "bvec4" => "vec4<bool>".into(),
        "mat2" => "mat2x2<f32>".into(),
        "mat3" => "mat3x3<f32>".into(),
        "mat4" => "mat4x4<f32>".into(),
        other => other.into(),
    }
}

struct TranspileCtx<'a> {
    stage: Stage,
    user_uniforms: &'a [String],
    bool_uniforms: &'a HashSet<String>,
    user_array_scalars: &'a HashMap<String, UniformType>,
    samplers: &'a [String],
    varyings: &'a [String],
    var_dims: HashMap<String, u8>,
    shadowed_locals: HashSet<String>,
}

impl<'a> TranspileCtx<'a> {
    fn new(
        stage: Stage,
        user_uniforms: &'a [String],
        bool_uniforms: &'a HashSet<String>,
        user_array_scalars: &'a HashMap<String, UniformType>,
        samplers: &'a [String],
        varyings: &'a [String],
        base_dims: &HashMap<String, u8>,
    ) -> Self {
        Self {
            stage,
            user_uniforms,
            bool_uniforms,
            user_array_scalars,
            samplers,
            varyings,
            var_dims: base_dims.clone(),
            shadowed_locals: HashSet::new(),
        }
    }
}

fn glsl_type_dim(ty: &str) -> Option<u8> {
    match ty.trim() {
        "float" | "int" | "uint" | "bool" => Some(1),
        "vec2" | "ivec2" | "uvec2" | "bvec2" => Some(2),
        "vec3" | "ivec3" | "uvec3" | "bvec3" => Some(3),
        "vec4" | "ivec4" | "uvec4" | "bvec4" => Some(4),
        _ => None,
    }
}

fn parse_global_dim(decl: &str) -> Option<(String, u8)> {
    let rest = decl.trim().strip_prefix("const ").unwrap_or(decl.trim()).trim();
    let mut words = rest.split_whitespace();
    let ty = words.next()?;
    let dim = glsl_type_dim(ty)?;
    let after = rest[ty.len()..].trim();
    let name = after
        .split(|c: char| c == '=' || c == '[' || c == ',' || c.is_whitespace())
        .next()?
        .trim();
    if name.is_empty() {
        None
    } else {
        Some((name.to_string(), dim))
    }
}

fn translate_global_decl(decl: &str) -> String {
    let trimmed = decl.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let is_const = trimmed.starts_with("const ");
    let rest = if is_const {
        trimmed.strip_prefix("const ").unwrap().trim()
    } else {
        trimmed
    };
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() < 2 {
        return String::new();
    }
    let ty = tokens[0];
    if !is_glsl_type(ty) {
        return String::new();
    }
    let wgsl_ty = map_glsl_type(ty);
    let after_ty = rest[ty.len()..].trim();
    let keyword = if is_const { "const" } else { "var<private>" };
    let empty_set = HashSet::new();
    let empty_u = HashMap::new();
    let empty_d = HashMap::new();
    let ctx = TranspileCtx::new(
        Stage::Fragment,
        &[],
        &empty_set,
        &empty_u,
        &[],
        &[],
        &empty_d,
    );
    if let Some(eq) = after_ty.find('=') {
        let name = after_ty[..eq].trim();
        let init = translate_expr(after_ty[eq + 1..].trim(), &ctx);
        format!("{keyword} {name}: {wgsl_ty} = {init};")
    } else {
        format!("{keyword} {after_ty}: {wgsl_ty};")
    }
}

fn translate_function(func: &HelperFunc, ctx: &mut TranspileCtx<'_>) -> String {
    let mut wgsl_params = Vec::new();
    let mut shadow_decls = String::new();
    for p in split_top_level(&func.params, ',') {
        let p = p.trim();
        if p.is_empty() || p == "void" {
            continue;
        }
        let parts: Vec<&str> = p
            .split_whitespace()
            .filter(|t| !matches!(*t, "in" | "out" | "inout" | "const" | "lowp" | "mediump" | "highp"))
            .collect();
        if parts.len() >= 2 {
            let pty = map_glsl_type(parts[0]);
            let pname = parts[1];
            if let Some(d) = glsl_type_dim(parts[0]) {
                ctx.var_dims.insert(pname.to_string(), d);
            }
            ctx.shadowed_locals.insert(pname.to_string());
            // GLSL parameters are mutable by value; WGSL parameters are immutable.
            // Shadow every parameter with a mutable local `var` so assignments work.
            wgsl_params.push(format!("_p_{pname}: {pty}"));
            shadow_decls.push_str(&format!("    var {pname}: {pty} = _p_{pname};\n"));
        }
    }
    let ret = map_glsl_type(&func.ret_type);
    let ret_sig = if ret == "void" {
        String::new()
    } else {
        format!(" -> {ret}")
    };
    let body = translate_body(&func.body, ctx);
    format!(
        "fn {}({}){} {{\n{}{}\n}}\n",
        func.name,
        wgsl_params.join(", "),
        ret_sig,
        shadow_decls,
        body
    )
}

fn translate_body(body: &str, ctx: &mut TranspileCtx<'_>) -> String {
    let mut out = String::new();
    let mut i = 0;
    translate_stmt_seq(body, &mut i, 1, ctx, &mut out);
    out
}

fn translate_stmt_seq(
    src: &str,
    i: &mut usize,
    indent: usize,
    ctx: &mut TranspileCtx<'_>,
    out: &mut String,
) {
    let bytes = src.as_bytes();
    while *i < bytes.len() {
        skip_ws(bytes, i);
        if *i >= bytes.len() {
            break;
        }
        if bytes[*i] == b';' {
            *i += 1;
            continue;
        }
        if bytes[*i] == b'}' {
            break;
        }
        translate_one_stmt(src, i, indent, ctx, out);
    }
}

fn starts_with_kw(s: &str, kw: &str) -> bool {
    if !s.starts_with(kw) {
        return false;
    }
    match s.as_bytes().get(kw.len()) {
        None => true,
        Some(&b) => !is_ident_char(b),
    }
}

fn read_paren_group<'a>(src: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = src.as_bytes();
    skip_ws(bytes, i);
    if *i >= bytes.len() || bytes[*i] != b'(' {
        return None;
    }
    let close = find_matching_paren(src, *i)?;
    let inside = &src[*i + 1..close];
    *i = close + 1;
    Some(inside)
}

fn translate_block_or_single_stmt(
    src: &str,
    i: &mut usize,
    indent: usize,
    ctx: &mut TranspileCtx<'_>,
    out: &mut String,
) {
    let bytes = src.as_bytes();
    skip_ws(bytes, i);
    let pad = "    ".repeat(indent);
    if *i < bytes.len() && bytes[*i] == b'{' {
        *i += 1;
        out.push_str(" {\n");
        translate_stmt_seq(src, i, indent + 1, ctx, out);
        skip_ws(bytes, i);
        if *i < bytes.len() && bytes[*i] == b'}' {
            *i += 1;
        }
        out.push_str(&format!("{pad}}}"));
    } else {
        out.push_str(" {\n");
        translate_one_stmt(src, i, indent + 1, ctx, out);
        out.push_str(&format!("{pad}}}"));
    }
}

fn translate_one_stmt(
    src: &str,
    i: &mut usize,
    indent: usize,
    ctx: &mut TranspileCtx<'_>,
    out: &mut String,
) {
    let bytes = src.as_bytes();
    skip_ws(bytes, i);
    if *i >= bytes.len() {
        return;
    }
    let pad = "    ".repeat(indent);
    let rest = &src[*i..];

    // Nested block `{ ... }`
    if bytes[*i] == b'{' {
        *i += 1;
        out.push_str(&format!("{pad}{{\n"));
        translate_stmt_seq(src, i, indent + 1, ctx, out);
        skip_ws(bytes, i);
        if *i < bytes.len() && bytes[*i] == b'}' {
            *i += 1;
        }
        out.push_str(&format!("{pad}}}\n"));
        return;
    }

    // `if (cond) body [else body]`
    if starts_with_kw(rest, "if") {
        *i += 2;
        if let Some(cond) = read_paren_group(src, i) {
            let cond_tr = translate_expr(cond.trim(), ctx);
            out.push_str(&format!("{pad}if ({cond_tr})"));
            translate_block_or_single_stmt(src, i, indent, ctx, out);
            loop {
                let save = *i;
                skip_ws(bytes, i);
                if *i < bytes.len() && starts_with_kw(&src[*i..], "else") {
                    *i += 4;
                    skip_ws(bytes, i);
                    if *i < bytes.len() && starts_with_kw(&src[*i..], "if") {
                        *i += 2;
                        if let Some(c2) = read_paren_group(src, i) {
                            let c2_tr = translate_expr(c2.trim(), ctx);
                            out.push_str(&format!(" else if ({c2_tr})"));
                            translate_block_or_single_stmt(src, i, indent, ctx, out);
                            continue;
                        }
                    }
                    out.push_str(" else");
                    translate_block_or_single_stmt(src, i, indent, ctx, out);
                    break;
                } else {
                    *i = save;
                    break;
                }
            }
            out.push('\n');
            return;
        }
    }

    // `for (init; cond; step) body`
    if starts_with_kw(rest, "for") {
        *i += 3;
        if let Some(inside) = read_paren_group(src, i) {
            let parts = split_top_level(inside, ';');
            if parts.len() == 3 {
                let init = translate_decl_or_expr(parts[0].trim(), ctx, false);
                let cond = translate_expr(parts[1].trim(), ctx);
                let step = translate_loop_step(parts[2].trim(), ctx);
                out.push_str(&format!("{pad}for ({init}; {cond}; {step})"));
                translate_block_or_single_stmt(src, i, indent, ctx, out);
                out.push('\n');
                return;
            }
        }
    }

    // `while (cond) body`
    if starts_with_kw(rest, "while") {
        *i += 5;
        if let Some(cond) = read_paren_group(src, i) {
            let cond_tr = translate_expr(cond.trim(), ctx);
            out.push_str(&format!("{pad}while ({cond_tr})"));
            translate_block_or_single_stmt(src, i, indent, ctx, out);
            out.push('\n');
            return;
        }
    }

    // Simple statement terminated by `;` (tracking parens/brackets).
    let start = *i;
    let mut depth = 0i32;
    while *i < bytes.len() {
        match bytes[*i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b';' if depth == 0 => {
                let stmt = src[start..*i].trim();
                *i += 1;
                if !stmt.is_empty() {
                    let tr = translate_simple_stmt(stmt, ctx);
                    out.push_str(&format!("{pad}{tr}\n"));
                }
                return;
            }
            b'}' if depth == 0 => {
                break;
            }
            _ => {}
        }
        *i += 1;
    }
    let tail = src[start..*i].trim();
    if !tail.is_empty() {
        let tr = translate_simple_stmt(tail, ctx);
        out.push_str(&format!("{pad}{tr}\n"));
    }
}

fn translate_loop_step(step: &str, ctx: &TranspileCtx<'_>) -> String {
    let t = step.trim();
    if let Some(var) = t.strip_prefix("++").or_else(|| t.strip_suffix("++")) {
        let v = translate_expr(var.trim(), ctx);
        return format!("{v} += 1");
    }
    if let Some(var) = t.strip_prefix("--").or_else(|| t.strip_suffix("--")) {
        let v = translate_expr(var.trim(), ctx);
        return format!("{v} -= 1");
    }
    translate_expr(t, ctx)
}

fn translate_simple_stmt(stmt: &str, ctx: &mut TranspileCtx<'_>) -> String {
    let t = stmt.trim();
    if matches!(t, "discard" | "break" | "continue" | "return") {
        return format!("{t};");
    }
    // Rewrite `DoFog(col, fogval)` -> `col = gm_DoFog(col, fogval);`
    if let Some(rest) = t.strip_prefix("DoFog") {
        let rest_t = rest.trim_start();
        if rest_t.starts_with('(') {
            if let Some(close) = find_matching_paren(rest_t, 0) {
                let args = split_top_level(&rest_t[1..close], ',');
                if args.len() == 2 {
                    let a0 = translate_expr(args[0].trim(), ctx);
                    let a1 = translate_expr(args[1].trim(), ctx);
                    return format!("{a0} = gm_DoFog({a0}, {a1});");
                }
            }
        }
    }
    // Standalone `++x` / `x++` / `--x` / `x--` -> `x += 1;` / `x -= 1;` (works for both i32 and f32 in WGSL).
    if let Some(var) = t.strip_prefix("++").or_else(|| t.strip_suffix("++")) {
        let v = translate_expr(var.trim(), ctx);
        return format!("{v} += 1;");
    }
    if let Some(var) = t.strip_prefix("--").or_else(|| t.strip_suffix("--")) {
        let v = translate_expr(var.trim(), ctx);
        return format!("{v} -= 1;");
    }
    // Rewrite multi-component swizzle assignments (`v.rgb = ...`, `v.xy *= ...`), which WGSL forbids.
    if let Some(rewritten) = try_rewrite_swizzle_assign(t, ctx) {
        return rewritten;
    }
    translate_decl_or_expr(t, ctx, true)
}

fn try_rewrite_swizzle_assign(stmt: &str, ctx: &TranspileCtx<'_>) -> Option<String> {
    let eq_pos = find_assignment_eq(stmt)?;
    let (op_start, compound_op) = if eq_pos > 0 {
        match stmt.as_bytes()[eq_pos - 1] {
            b'+' => (eq_pos - 1, Some('+')),
            b'-' => (eq_pos - 1, Some('-')),
            b'*' => (eq_pos - 1, Some('*')),
            b'/' => (eq_pos - 1, Some('/')),
            _ => (eq_pos, None),
        }
    } else {
        (eq_pos, None)
    };
    let lhs = stmt[..op_start].trim();
    let rhs = stmt[eq_pos + 1..].trim();
    // Skip declarations (`vec3 x = ...`) or non-swizzle targets.
    if lhs.contains(char::is_whitespace) {
        return None;
    }
    let dot = lhs.rfind('.')?;
    let base = lhs[..dot].trim();
    let swiz = lhs[dot + 1..].trim();
    if base.is_empty() || swiz.len() < 2 || swiz.len() > 4 {
        return None;
    }
    if !swiz
        .bytes()
        .all(|b| matches!(b, b'x' | b'y' | b'z' | b'w' | b'r' | b'g' | b'b' | b'a' | b's' | b't' | b'p' | b'q'))
    {
        return None;
    }
    let base_tr = translate_expr(base, ctx);
    let rhs_tr = translate_expr(rhs, ctx);
    let rhs_expr = if let Some(op) = compound_op {
        format!("({base_tr}.{swiz}) {op} ({rhs_tr})")
    } else {
        rhs_tr
    };
    let comps = ['x', 'y', 'z', 'w'];
    let mut assigns = String::new();
    for (idx, ch) in swiz.chars().enumerate() {
        assigns.push_str(&format!(" {base_tr}.{ch} = _gm_sw.{};", comps[idx]));
    }
    Some(format!("{{ let _gm_sw = {rhs_expr};{assigns} }}"))
}

fn translate_decl_or_expr(stmt: &str, ctx: &mut TranspileCtx<'_>, add_semi: bool) -> String {
    let semi = if add_semi { ";" } else { "" };
    let is_const = stmt.starts_with("const ");
    let rest = if is_const {
        stmt.strip_prefix("const ").unwrap().trim()
    } else {
        stmt
    };
    let mut words = rest.split_whitespace();
    if let Some(first) = words.next() {
        let first_clean = first.trim_end_matches(';');
        if is_glsl_type(first_clean) {
            let after_ty = rest[first_clean.len()..].trim();
            // Ensure this isn't a constructor call like `vec4(...)`.
            if !after_ty.starts_with('(') {
                let wgsl_ty = map_glsl_type(first_clean);
                let dim = glsl_type_dim(first_clean);
                let kw = if is_const { "let" } else { "var" };
                let parts = split_top_level(after_ty, ',');
                let mut decls = Vec::new();
                for part in parts {
                    let p = part.trim();
                    if p.is_empty() {
                        continue;
                    }
                    if let Some(eq) = find_top_level_char(p, '=') {
                        let lhs = p[..eq].trim();
                        // Evaluate RHS BEFORE shadowing `lhs` so `float X = X * 2.0;` reads uniform `gm_user.X`!
                        let rhs = translate_expr(p[eq + 1..].trim(), ctx);
                        let var_name = lhs.split('[').next().unwrap_or(lhs).trim();
                        if let Some(d) = dim {
                            ctx.var_dims.insert(var_name.to_string(), d);
                        }
                        ctx.shadowed_locals.insert(var_name.to_string());
                        decls.push(format!("{kw} {lhs}: {wgsl_ty} = {rhs}{semi}"));
                    } else {
                        let var_name = p.split('[').next().unwrap_or(p).trim();
                        if let Some(d) = dim {
                            ctx.var_dims.insert(var_name.to_string(), d);
                        }
                        ctx.shadowed_locals.insert(var_name.to_string());
                        decls.push(format!("{kw} {p}: {wgsl_ty}{semi}"));
                    }
                }
                return decls.join(" ");
            }
        }
    }
    let expr = translate_expr(stmt, ctx);
    format!("{expr}{semi}")
}

fn translate_expr(expr: &str, ctx: &TranspileCtx<'_>) -> String {
    let mut s = expr.to_string();

    // Rewrite ternary `cond ? a : b` -> `select(b, a, cond)`.
    s = rewrite_ternary(&s);

    // Rewrite vector equality/inequality (`vec3 == vec3` -> `all(vec3 == vec3)`).
    s = rewrite_vec_eq(&s, &ctx.var_dims);

    // Rewrite `clamp(vecN, scalar, scalar)` / `min(vecN, scalar)` / `max(vecN, scalar)`.
    s = rewrite_vec_scalar_builtins(&s, &ctx.var_dims);

    // Rewrite `mod(a, b)` -> `gm_mod_f` / `gm_mod_v2` / `gm_mod_v3` / `gm_mod_v4`.
    s = rewrite_mod(&s, &ctx.var_dims);

    // Rewrite `texture2D(tex, uv)` / `texture(tex, uv)` -> `textureSample(tex, sampler, uv)`.
    s = rewrite_texture2d(&s, ctx.samplers);

    // Rewrite `atan(y, x)` (2-arg) -> `atan2(y, x)`.
    s = rewrite_atan2(&s);

    // Rewrite GLSL built-in function names.
    s = replace_ident(&s, "inversesqrt", "inverseSqrt");
    s = replace_ident(&s, "dFdx", "dpdx");
    s = replace_ident(&s, "dFdy", "dpdy");

    // Rewrite GLSL type constructors (`vec2(` -> `vec2<f32>(`, `float(` -> `f32(`, etc.).
    for (glsl, wgsl) in [
        ("vec2", "vec2<f32>"),
        ("vec3", "vec3<f32>"),
        ("vec4", "vec4<f32>"),
        ("ivec2", "vec2<i32>"),
        ("ivec3", "vec3<i32>"),
        ("ivec4", "vec4<i32>"),
        ("uvec2", "vec2<u32>"),
        ("uvec3", "vec3<u32>"),
        ("uvec4", "vec4<u32>"),
        ("bvec2", "vec2<bool>"),
        ("bvec3", "vec3<bool>"),
        ("bvec4", "vec4<bool>"),
        ("mat2", "mat2x2<f32>"),
        ("mat3", "mat3x3<f32>"),
        ("mat4", "mat4x4<f32>"),
        ("float", "f32"),
        ("int", "i32"),
        ("uint", "u32"),
    ] {
        s = replace_call_ident(&s, glsl, wgsl);
    }

    // Rewrite GM built-in uniforms.
    s = replace_ident(&s, "gm_Matrices", "gm_builtin.gm_Matrices");
    s = replace_ident(&s, "gm_FogColour", "gm_builtin.gm_FogColour");
    s = replace_ident(&s, "gm_PS_FogEnabled", "(gm_builtin.gm_FogParams.x > 0.5)");
    s = replace_ident(&s, "gm_VS_FogEnabled", "(gm_builtin.gm_FogParams.x > 0.5)");
    s = replace_ident(&s, "gm_FogStart", "gm_builtin.gm_FogParams.y");
    s = replace_ident(&s, "gm_RcpFogRange", "gm_builtin.gm_FogParams.z");
    s = replace_ident(&s, "gm_AlphaTestEnabled", "(gm_builtin.gm_AlphaTest.x > 0.5)");
    s = replace_ident(&s, "gm_AlphaRefValue", "gm_builtin.gm_AlphaTest.y");

    // Rewrite stage-specific built-ins & attributes/varyings.
    match ctx.stage {
        Stage::Vertex => {
            s = replace_ident(&s, "gl_Position", "out.position");
            s = replace_ident(&s, "in_Position", "in.in_Position");
            s = replace_ident(&s, "in_Colour", "in.in_Colour");
            s = replace_ident(&s, "in_TextureCoord", "in.in_TextureCoord");
            s = replace_ident(&s, "in_Normal", "in.in_Normal");
            for v in ctx.varyings {
                if !ctx.shadowed_locals.contains(v) {
                    s = replace_ident(&s, v, &format!("out.{v}"));
                }
            }
        }
        Stage::Fragment => {
            s = replace_ident(&s, "gl_FragCoord", "in.position");
            for v in ctx.varyings {
                if !ctx.shadowed_locals.contains(v) {
                    s = replace_ident(&s, v, &format!("in.{v}"));
                }
            }
        }
    }

    // Rewrite user uniforms -> `gm_user.<name>` (skipping any shadowed local variable names).
    for u in ctx.user_uniforms {
        if ctx.shadowed_locals.contains(u) {
            continue;
        }
        if ctx.bool_uniforms.contains(u) {
            s = replace_ident(&s, u, &format!("(gm_user.{u} != 0)"));
        } else if let Some(&elem_ty) = ctx.user_array_scalars.get(u) {
            let swizzle = match elem_ty {
                UniformType::Float | UniformType::Int => Some(".x"),
                UniformType::Vec2 | UniformType::IVec2 => Some(".xy"),
                UniformType::Vec3 | UniformType::IVec3 => Some(".xyz"),
                _ => None,
            };
            s = replace_ident(&s, u, &format!("gm_user.{u}"));
            if let Some(sw) = swizzle {
                s = append_swizzle_to_indexed(&s, &format!("gm_user.{u}"), sw);
            }
        } else {
            s = replace_ident(&s, u, &format!("gm_user.{u}"));
        }
    }

    s
}

/// Best-effort vector dimension inference (`1`, `2`, `3`, `4`) for a GLSL expression.
fn infer_vec_dim(expr: &str, var_dims: &HashMap<String, u8>) -> u8 {
    let mut t = expr.trim();
    while t.starts_with('(') && t.ends_with(')') && find_matching_paren(t, 0) == Some(t.len() - 1) {
        t = t[1..t.len() - 1].trim();
    }
    if t.is_empty() {
        return 1;
    }
    // Check top-level binary arithmetic (`+`, `-`, `*`, `/`) -> max dim of operands.
    let bytes = t.as_bytes();
    let mut depth = 0i32;
    for i in (0..bytes.len()).rev() {
        match bytes[i] {
            b')' | b']' => depth += 1,
            b'(' | b'[' => depth -= 1,
            b'+' | b'-' if depth == 0 && i > 0 => {
                // Skip unary sign or exponent `1e-5`.
                let prev = bytes[i - 1];
                if !matches!(prev, b'+' | b'-' | b'*' | b'/' | b'(' | b',' | b'e' | b'E') {
                    let ld = infer_vec_dim(&t[..i], var_dims);
                    let rd = infer_vec_dim(&t[i + 1..], var_dims);
                    return ld.max(rd);
                }
            }
            _ => {}
        }
    }
    for i in (0..bytes.len()).rev() {
        match bytes[i] {
            b')' | b']' => depth += 1,
            b'(' | b'[' => depth -= 1,
            b'*' | b'/' if depth == 0 && i > 0 => {
                let ld = infer_vec_dim(&t[..i], var_dims);
                let rd = infer_vec_dim(&t[i + 1..], var_dims);
                return ld.max(rd);
            }
            _ => {}
        }
    }
    // Trailing swizzle `.rgb`, `.xy`, `.x`, etc.
    if let Some(dot) = find_trailing_dot(t) {
        let sw = t[dot + 1..].trim();
        if !sw.is_empty()
            && sw.len() <= 4
            && sw
                .bytes()
                .all(|b| matches!(b, b'x' | b'y' | b'z' | b'w' | b'r' | b'g' | b'b' | b'a' | b's' | b't' | b'p' | b'q'))
        {
            return sw.len() as u8;
        }
    }
    // Trailing array/vector index `u_uv[0]` -> scalar component of vector.
    if t.ends_with(']') {
        if let Some(open) = t.rfind('[') {
            if find_matching_bracket(t, open) == Some(t.len() - 1) {
                return 1;
            }
        }
    }
    // Constructor or function call.
    if let Some(open) = t.find('(') {
        if find_matching_paren(t, open) == Some(t.len() - 1) {
            let fname = t[..open].trim();
            match fname {
                "vec2" | "ivec2" | "uvec2" | "bvec2" | "vec2<f32>" => return 2,
                "vec3" | "ivec3" | "uvec3" | "bvec3" | "vec3<f32>" => return 3,
                "vec4" | "ivec4" | "uvec4" | "bvec4" | "vec4<f32>" | "texture2D" | "texture"
                | "textureSample" => return 4,
                "float" | "int" | "uint" | "dot" | "length" | "distance" | "atan" | "atan2" => {
                    return 1;
                }
                "abs" | "fract" | "floor" | "ceil" | "sin" | "cos" | "tan" | "sqrt" | "pow"
                | "min" | "max" | "clamp" | "mix" | "mod" | "normalize" | "sign" | "exp"
                | "log" | "step" | "smoothstep" => {
                    let args = split_top_level(&t[open + 1..t.len() - 1], ',');
                    if let Some(a0) = args.first() {
                        return infer_vec_dim(a0, var_dims);
                    }
                }
                _ => {}
            }
        }
    }
    // Identifier lookup.
    if let Some(&d) = var_dims.get(t) {
        return d;
    }
    1
}

fn find_trailing_dot(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    for i in (0..bytes.len()).rev() {
        match bytes[i] {
            b')' | b']' => depth += 1,
            b'(' | b'[' => depth -= 1,
            b'.' if depth == 0 => {
                // Make sure this isn't a float literal like `1.0` or `.5`.
                let after_digit = bytes.get(i + 1).is_some_and(|b| b.is_ascii_digit());
                if !after_digit {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn splat_if_scalar(arg: &str, target_dim: u8, var_dims: &HashMap<String, u8>) -> String {
    let t = arg.trim();
    if target_dim >= 2 && infer_vec_dim(t, var_dims) == 1 {
        format!("vec{target_dim}({t})")
    } else {
        t.to_string()
    }
}

fn rewrite_vec_scalar_builtins(src: &str, var_dims: &HashMap<String, u8>) -> String {
    let mut result = src.to_string();
    for (fname, expected_args) in [("clamp", 3usize), ("min", 2), ("max", 2)] {
        let mut out = String::with_capacity(result.len() + 16);
        let mut i = 0;
        let bytes = result.as_bytes();
        while i < bytes.len() {
            if result[i..].starts_with(fname) && (i == 0 || !is_ident_char(bytes[i - 1])) {
                let after = i + fname.len();
                if after < bytes.len() && bytes[after] == b'(' {
                    if let Some(close) = find_matching_paren(&result, after) {
                        let inner = rewrite_vec_scalar_builtins(&result[after + 1..close], var_dims);
                        let args = split_top_level(&inner, ',');
                        if args.len() == expected_args {
                            let max_dim = args
                                .iter()
                                .map(|a| infer_vec_dim(a, var_dims))
                                .max()
                                .unwrap_or(1);
                            if max_dim >= 2 {
                                let splatted: Vec<String> = args
                                    .iter()
                                    .map(|a| splat_if_scalar(a, max_dim, var_dims))
                                    .collect();
                                out.push_str(&format!("{fname}({})", splatted.join(", ")));
                                i = close + 1;
                                continue;
                            }
                        }
                        out.push_str(&format!("{fname}({inner})"));
                        i = close + 1;
                        continue;
                    }
                }
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        result = out;
    }
    result
}

/// Rewrites GLSL vector equality (`v1 == v2` -> `all(v1 == v2)`, `v1 != v2` -> `any(v1 != v2)`).
fn rewrite_vec_eq(src: &str, var_dims: &HashMap<String, u8>) -> String {
    let trimmed = src.trim();
    // Recurse into `||` and `&&` clauses first.
    for sep in ["||", "&&"] {
        let parts = split_top_level_str(trimmed, sep);
        if parts.len() > 1 {
            let mapped: Vec<String> = parts
                .into_iter()
                .map(|p| rewrite_vec_eq(p, var_dims))
                .collect();
            return mapped.join(&format!(" {sep} "));
        }
    }
    // Unwrap outer parens for inspection, preserving them if wrapped.
    if trimmed.starts_with('(')
        && trimmed.ends_with(')')
        && find_matching_paren(trimmed, 0) == Some(trimmed.len() - 1)
    {
        let inner = rewrite_vec_eq(&trimmed[1..trimmed.len() - 1], var_dims);
        return format!("({inner})");
    }
    for (op, wrap) in [("==", "all"), ("!=", "any")] {
        let parts = split_top_level_str(trimmed, op);
        if parts.len() == 2 {
            let ld = infer_vec_dim(parts[0], var_dims);
            let rd = infer_vec_dim(parts[1], var_dims);
            if ld >= 2 || rd >= 2 {
                return format!("{wrap}({} {op} {})", parts[0].trim(), parts[1].trim());
            }
        }
    }
    src.to_string()
}

fn split_top_level_str<'a>(s: &'a str, delim: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let bytes = s.as_bytes();
    let dlen = delim.len();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ if depth == 0 && s[i..].starts_with(delim) => {
                out.push(&s[start..i]);
                i += dlen;
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn append_swizzle_to_indexed(src: &str, prefix: &str, swizzle: &str) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    let bytes = src.as_bytes();
    while i < bytes.len() {
        if src[i..].starts_with(prefix) {
            let after = i + prefix.len();
            if after < bytes.len() && bytes[after] == b'[' {
                if let Some(close) = find_matching_bracket(src, after) {
                    out.push_str(&src[i..=close]);
                    out.push_str(swizzle);
                    i = close + 1;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn rewrite_texture2d(src: &str, custom_samplers: &[String]) -> String {
    let mut result = src.to_string();
    for fn_name in ["texture2D", "texture"] {
        let mut out = String::with_capacity(result.len() + 32);
        let mut i = 0;
        let bytes = result.as_bytes();
        while i < bytes.len() {
            if result[i..].starts_with(fn_name)
                && (i == 0 || !is_ident_char(bytes[i - 1]))
            {
                let after = i + fn_name.len();
                let mut j = after;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'(' {
                    if let Some(close) = find_matching_paren(&result, j) {
                        let args = split_top_level(&result[j + 1..close], ',');
                        if args.len() >= 2 {
                            let tex = args[0].trim();
                            let uv = args[1].trim();
                            let samp = if tex == "gm_BaseTexture" {
                                "gm_BaseSampler".to_string()
                            } else if custom_samplers.iter().any(|s| s == tex) {
                                format!("{tex}_sampler")
                            } else {
                                "gm_BaseSampler".to_string()
                            };
                            out.push_str(&format!("textureSample({tex}, {samp}, {uv})"));
                            i = close + 1;
                            continue;
                        }
                    }
                }
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        result = out;
    }
    result
}

fn rewrite_mod(src: &str, var_dims: &HashMap<String, u8>) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    let bytes = src.as_bytes();
    while i < bytes.len() {
        if src[i..].starts_with("mod") && (i == 0 || !is_ident_char(bytes[i - 1])) {
            let after = i + 3;
            if after < bytes.len() && bytes[after] == b'(' {
                if let Some(close) = find_matching_paren(src, after) {
                    let inside = rewrite_mod(&src[after + 1..close], var_dims);
                    let args = split_top_level(&inside, ',');
                    if args.len() == 2 {
                        let d0 = infer_vec_dim(args[0], var_dims);
                        let d1 = infer_vec_dim(args[1], var_dims);
                        let dim = d0.max(d1);
                        let (helper, a0, a1) = match dim {
                            4 => (
                                "gm_mod_v4",
                                splat_if_scalar(args[0], 4, var_dims),
                                splat_if_scalar(args[1], 4, var_dims),
                            ),
                            3 => (
                                "gm_mod_v3",
                                splat_if_scalar(args[0], 3, var_dims),
                                splat_if_scalar(args[1], 3, var_dims),
                            ),
                            2 => (
                                "gm_mod_v2",
                                splat_if_scalar(args[0], 2, var_dims),
                                splat_if_scalar(args[1], 2, var_dims),
                            ),
                            _ => (
                                "gm_mod_f",
                                args[0].trim().to_string(),
                                args[1].trim().to_string(),
                            ),
                        };
                        out.push_str(&format!("{helper}({a0}, {a1})"));
                        i = close + 1;
                        continue;
                    }
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn rewrite_atan2(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + 8);
    let mut i = 0;
    let bytes = src.as_bytes();
    while i < bytes.len() {
        if src[i..].starts_with("atan") && (i == 0 || !is_ident_char(bytes[i - 1])) {
            let after = i + 4;
            if after < bytes.len() && bytes[after] == b'(' {
                if let Some(close) = find_matching_paren(src, after) {
                    let args = split_top_level(&src[after + 1..close], ',');
                    if args.len() == 2 {
                        out.push_str(&format!("atan2({}, {})", args[0].trim(), args[1].trim()));
                        i = close + 1;
                        continue;
                    }
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn rewrite_ternary(src: &str) -> String {
    // Handles simple `lhs = cond ? a : b` or `cond ? a : b` at top-level.
    if let Some(q_pos) = find_top_level_char(src, '?') {
        if let Some(c_rel) = find_top_level_char(&src[q_pos + 1..], ':') {
            let c_pos = q_pos + 1 + c_rel;
            let before = src[..q_pos].trim();
            let a = src[q_pos + 1..c_pos].trim();
            let b = src[c_pos + 1..].trim();
            // If there is an assignment `lhs = cond`, split at the last top-level `=`.
            if let Some(eq_pos) = find_assignment_eq(before) {
                let lhs = before[..eq_pos + 1].trim();
                let cond = before[eq_pos + 1..].trim();
                return format!("{lhs} select({b}, {a}, {cond})");
            }
            if let Some(ret_rest) = before.strip_prefix("return ") {
                return format!("return select({b}, {a}, {})", ret_rest.trim());
            }
            return format!("select({b}, {a}, {before})");
        }
    }
    src.to_string()
}

fn find_assignment_eq(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut found = None;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'=' if depth == 0 => {
                let prev = i.checked_sub(1).map(|p| bytes[p]);
                let next = bytes.get(i + 1).copied();
                if !matches!(prev, Some(b'=' | b'!' | b'<' | b'>')) && next != Some(b'=') {
                    found = Some(i);
                }
            }
            _ => {}
        }
    }
    found
}

fn is_glsl_type(word: &str) -> bool {
    matches!(
        word,
        "float"
            | "int"
            | "uint"
            | "bool"
            | "vec2"
            | "vec3"
            | "vec4"
            | "ivec2"
            | "ivec3"
            | "ivec4"
            | "uvec2"
            | "uvec3"
            | "uvec4"
            | "bvec2"
            | "bvec3"
            | "bvec4"
            | "mat2"
            | "mat3"
            | "mat4"
    )
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn replace_ident(src: &str, ident: &str, replacement: &str) -> String {
    if !src.contains(ident) {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let id_len = ident.len();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if src[i..].starts_with(ident) {
            let before_ok = i == 0 || (!is_ident_char(bytes[i - 1]) && bytes[i - 1] != b'.');
            let after_ok = i + id_len >= bytes.len() || !is_ident_char(bytes[i + id_len]);
            if before_ok && after_ok {
                out.push_str(replacement);
                i += id_len;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn replace_call_ident(src: &str, ident: &str, replacement: &str) -> String {
    if !src.contains(ident) {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let id_len = ident.len();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if src[i..].starts_with(ident) {
            let before_ok = i == 0 || (!is_ident_char(bytes[i - 1]) && bytes[i - 1] != b'.');
            let after_idx = i + id_len;
            let after_ok = after_idx < bytes.len() && bytes[after_idx] == b'(';
            if before_ok && after_ok {
                out.push_str(replacement);
                i += id_len;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    for (i, &b) in bytes.iter().enumerate().skip(open_idx) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_matching_bracket(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    for (i, &b) in bytes.iter().enumerate().skip(open_idx) {
        match b {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_top_level_char(s: &str, target: char) -> Option<usize> {
    let mut depth = 0i32;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            c if c == target && depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn split_top_level(s: &str, delim: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            c if c == delim && depth == 0 => {
                out.push(&s[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transpiles_standard_gm_passthrough_shader() {
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                vec4 object_space_pos = vec4(in_Position.x, in_Position.y, in_Position.z, 1.0);
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * object_space_pos;
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_FragColor = v_vColour * texture2D(gm_BaseTexture, v_vTexcoord);
            }
        "#;
        let res = transpile_gm_shader("shd_passthrough", vs, fs).unwrap();
        assert!(res.wgsl.contains("@vertex"));
        assert!(res.wgsl.contains("@fragment"));
        assert!(res.wgsl.contains("out.position = gm_builtin.gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * object_space_pos;"));
        assert!(res.wgsl.contains("textureSample(gm_BaseTexture, gm_BaseSampler, in.v_vTexcoord)"));
        assert!(res.uniforms.is_empty());
        assert!(res.samplers.is_empty());
    }

    #[test]
    fn transpiles_custom_uniforms_samplers_loops_and_ternary() {
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4(in_Position, 1.0);
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            #define STRENGTH 0.5
            precision mediump float;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            uniform float u_time;
            uniform vec4 u_tint;
            uniform sampler2D u_lut;
            vec3 apply_tint(vec3 c, float t) {
                return mix(c, u_tint.rgb, t);
            }
            void main() {
                vec2 uv = v_vTexcoord;
                uv.x += sin(uv.y * 10.0 + u_time) * 0.01;
                vec4 base = texture2D(gm_BaseTexture, uv);
                vec4 lut = texture2D(u_lut, vec2(base.r, base.g));
                float k = base.a > 0.5 ? STRENGTH : 0.0;
                for (int i = 0; i < 2; i++) {
                    base.rgb = apply_tint(base.rgb, k);
                }
                gl_FragColor = vec4(mix(base.rgb, lut.rgb, 0.25), base.a) * v_vColour;
            }
        "#;
        let res = transpile_gm_shader("shd_custom", vs, fs).unwrap();
        assert_eq!(res.uniforms.len(), 2);
        assert_eq!(res.uniforms[0].name, "u_time");
        assert_eq!(res.uniforms[0].offset, 0);
        assert_eq!(res.uniforms[1].name, "u_tint");
        assert_eq!(res.uniforms[1].offset, 16);
        assert_eq!(res.samplers.len(), 1);
        assert_eq!(res.samplers[0].name, "u_lut");
        assert!(res.wgsl.contains("textureSample(u_lut, u_lut_sampler,"));
        assert!(res.wgsl.contains("select(0.0, 0.5, base.a > 0.5)"));
        assert!(res.wgsl.contains("for (var i: i32 = 0; i < 2; i += 1)"));
        assert!(res.wgsl.contains("gm_user.u_time"));
        assert!(res.wgsl.contains("gm_user.u_tint"));
    }

    #[test]
    fn custom_shader_does_not_append_post_colour_alpha_test() {
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4(in_Position, 1.0);
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void DoAlphaTest(vec4 SrcColour) {
                if (gm_AlphaTestEnabled) {
                    if (SrcColour.a <= gm_AlphaRefValue) {
                        discard;
                    }
                }
            }
            void main() {
                vec4 col = texture2D(gm_BaseTexture, v_vTexcoord);
                DoAlphaTest(col);
                gl_FragColor = v_vColour * col;
            }
        "#;
        let res = transpile_gm_shader("shd_pal_swapper_test", vs, fs).unwrap();
        assert!(res.wgsl.contains("DoAlphaTest(col);"));
        assert!(!res.wgsl.contains("gl_FragColor.a <= gm_builtin.gm_AlphaTest.y"));
    }

    #[cfg(feature = "gpu")]
    #[test]
    #[ignore]
    fn validate_all_deltarune_shaders_with_wgpu() {
        use std::collections::BTreeMap;
        use std::path::PathBuf;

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
            let archive = crate::archive::Archive::parse(&bytes).unwrap();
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
}
