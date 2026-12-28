//! The thing in a picture, cut free from what is behind it, becomes the thing itself in three dimensions, from
//! `backend/stage/solids.py`: the graphs the service is asked for. Asking the service, and making, reach it.

use serde_json::{Value, json};

/// The general BiRefNet (Comfy-Org/BiRefNet @ 884af709, `background_removal/birefnet.safetensors`). The scissors of the painted
/// things are made for thin structures and cut the flat middle out of a printed package (measured 2026-12-26).
pub const CUTTER: &str = "birefnet.safetensors";

/// One node of a graph: its kind and what it is given.
pub fn node(kind: &str, inputs: Value) -> Value {
    json!({"class_type": kind, "inputs": inputs})
}

/// The thing alone, in a picture of its own.
pub fn cutting(picture: &str, name: &str) -> Value {
    json!({
        "photo": node("LoadImage", json!({"image": picture})),
        "scissors": node("LoadBackgroundRemovalModel", json!({"bg_removal_name": CUTTER})),
        "thing": node("RemoveBackground", json!({"bg_removal_model": ["scissors", 0], "image": ["photo", 0], "resolution": 1024})),
        "rest": node("InvertMask", json!({"mask": ["thing", 0]})),
        "alone": node("JoinImageWithAlpha", json!({"image": ["photo", 0], "alpha": ["rest", 0]})),
        "out": node("SaveImage", json!({"images": ["alone", 0], "filename_prefix": name})),
    })
}

fn sample(model: &str, after: &str, latent: Value, (seed, steps, cfg): (i64, i64, f64), scheduler: &str) -> Value {
    node(
        "KSampler",
        json!({
            "model": [model, 0], "positive": [after, 0], "negative": [after, 1], "latent_image": latent, "seed": seed, "steps": steps,
            "cfg": cfg, "sampler_name": "euler", "scheduler": scheduler, "denoise": 1.0,
        }),
    )
}

/// ComfyUI's own template for Pixal3D, with a mesh and textures light enough for a phone. `picture` is the cut-out.
pub fn shaping(picture: &str, name: &str) -> Value {
    let mut graph = json!({
        "unet": node("UNETLoader", json!({"unet_name": "pixal3d_int8_convrot.safetensors", "weight_dtype": "default"})),
        "clip": node("CLIPVisionLoader", json!({"clip_name": "dino_v3_L_naf_fp32.safetensors"})),
        "shape_vae": node("VAELoader", json!({"vae_name": "trellis_2_shape_vae_bf16.safetensors"})),
        "skin_vae": node("VAELoader", json!({"vae_name": "trellis_2_texture_vae_bf16.safetensors"})),
        "photo": node("LoadImage", json!({"image": picture})),
        "mask": node("InvertMask", json!({"mask": ["photo", 1]})), // what the cut-out left
        "crop": node("ImageCropToMask", json!({"images": ["photo", 0], "masks": ["mask", 0], "width": 1024, "height": 1024,
            "pad_factor": 1.1, "grow_mask": 0, "background": "#000000"})),
        // the camera of the photograph, which this model lines the thing up with
        "lens": node("LoadMoGeModel", json!({"model_name": "moge_2_vitl_normal_fp16.safetensors"})),
        "geometry": node("MoGeInference", json!({"moge_model": ["lens", 0], "image": ["crop", 0], "resolution_level": 9,
            "fov_x_degrees": 0, "batch_size": 4, "force_projection": true, "apply_mask": true, "refine_steps": 3})),
        "fov": node("MoGeGeometryToFOV", json!({"moge_geometry": ["geometry", 0], "axis": "horizontal", "unit": "degrees"})),
        "seen": node("Pixal3DConditioning", json!({"clip_vision_model": ["clip", 0], "image": ["crop", 0], "camera_angle_x": ["fov", 0]})),
        "space_late": node("CFGOverride", json!({"model": ["unet", 0], "cfg": 1.0, "start_percent": 0.667, "end_percent": 1.0})),
        "space_calm": node("RescaleCFG", json!({"model": ["space_late", 0], "multiplier": 0.7})),
        "space_model": node("ModelSamplingSD3", json!({"model": ["space_calm", 0], "shift": 5.0})),
        "empty": node("EmptyTrellis2LatentStructure", json!({"batch_size": 1})),
        "space": sample("space_model", "seen", json!(["empty", 0]), (56, 12, 7.5), "normal"),
        "voxel": node("VaeDecodeStructureTrellis2", json!({"samples": ["space", 0], "vae": ["shape_vae", 0], "resolution": "32"})),
        "coarse": node("Trellis2ShapeStage", json!({"positive": ["seen", 0], "negative": ["seen", 1], "voxel": ["voxel", 0]})),
        "shape_late": node("CFGOverride", json!({"model": ["unet", 0], "cfg": 1.0, "start_percent": 0.769, "end_percent": 1.0})),
        "shape_model": node("RescaleCFG", json!({"model": ["shape_late", 0], "multiplier": 0.5})),
        "rough": sample("shape_model", "coarse", json!(["coarse", 2]), (42, 20, 7.5), "normal"),
        "fine": node("Trellis2UpsampleStage", json!({"positive": ["coarse", 0], "negative": ["coarse", 1], "shape_latent": ["rough", 0],
            "vae": ["shape_vae", 0], "target_resolution": 1536})),
        "shape": sample("shape_model", "fine", json!(["fine", 2]), (42, 12, 7.5), "simple"),
        "mesh": node("VaeDecodeShapeTrellis", json!({"samples": ["shape", 0], "vae": ["shape_vae", 0]})),
    });
    // The second half stands apart: `json!` cannot take an object this long.
    let skin = json!({
        "skin": node("Trellis2TextureStage", json!({"positive": ["fine", 0], "negative": ["fine", 1], "shape_latent": ["shape", 0]})),
        "paint": sample("unet", "skin", json!(["skin", 2]), (43, 12, 1.0), "normal"),
        "colours": node("VaeDecodeTextureTrellis", json!({"samples": ["paint", 0], "vae": ["skin_vae", 0], "shape_subdivides": ["mesh", 1]})),
        "whole": node("RemeshMesh", json!({"mesh": ["mesh", 0], "resolution": 768, "sign_mode": "solid", "sign_mode.fill": 20.0,
            "sign_mode.qef": false, "band": 1.0, "project_back": 0.0, "fix_poles": false, "smooth_iters": 20,
            "drop_small_components": 0.01, "precluster_max_verts": 20_000_000})),
        "few": node("DecimateMesh", json!({"mesh": ["whole", 0], "target_face_count": 100_000, "placement_mode": "midpoint"})),
        "smooth": node("MeshSmoothNormals", json!({"mesh": ["few", 0], "crease_angle": 180.0})),
        "unfolded": node("UnwrapMesh", json!({"mesh": ["smooth", 0], "segmenter": "pec", "resolution": 2048, "padding": 1,
            "weld_distance": 0.0002})),
        "baked": node("BakeTextureFromVoxel", json!({"mesh": ["unfolded", 0], "voxel_colors": ["colours", 0], "texture_size": 2048,
            "reference_mesh": ["mesh", 0]})),
        "bumps": node("BakeNormalMapFromMesh", json!({"low_poly": ["unfolded", 0], "high_poly": ["whole", 0], "resolution": 2048,
            "cage_distance": 0.05, "ignore_backfaces": true})),
        "painted": node("ApplyTextureToMesh", json!({"mesh": ["unfolded", 0], "base_color": ["baked", 0], "metallic": ["baked", 1],
            "roughness": ["baked", 2], "normal_map": ["bumps", 0]})),
        "soft": node("MeshSmoothNormals", json!({"mesh": ["painted", 0], "crease_angle": 180.0})),
        "solid": node("SaveGLB", json!({"mesh": ["soft", 0], "filename_prefix": name})),
    });
    if let (Value::Object(graph), Value::Object(skin)) = (&mut graph, skin) {
        graph.extend(skin);
    }
    graph
}
