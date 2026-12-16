pub const SD_CPP_RELEASE: &str = "master-1247-bb5af6a";
pub const SD_CPP_COMMIT: &str = "bb5af6a8ae0eb55b76586a1b0874e11dfdd701b3";
pub const SD_CPP_VULKAN_ASSET: &str =
    "https://github.com/leejet/stable-diffusion.cpp/releases/download/master-1247-bb5af6a/sd-master-bb5af6a-bin-win-vulkan-x64.zip";
pub const SD_CPP_VULKAN_ASSET_BYTES: u64 = 32_690_540;
pub const SD_CPP_VULKAN_ASSET_SHA256: &str =
    "e7eb629d08ba95cb8352e4262e6c11f9151db61631c83619287dc916ca7cb59e";
pub const LUX3D_COMMIT: &str = "e0991344b2ad7e31cca1e79bfb47d76b1a9ce8bb";

pub const PROMPT_PREFIX: &str =
    "single object, full body, plain white background, studio light, 3D figurine";
pub const TEXT_MODEL_MANIFEST: &str = include_str!("../manifests/text-to-image.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelPin {
    pub id: &'static str,
    pub file_name: &'static str,
    pub revision: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub license: &'static str,
}

pub const Z_IMAGE_Q4_K: ModelPin = ModelPin {
    id: "z-image-turbo-q4-k",
    file_name: "z_image_turbo-Q4_K.gguf",
    revision: "c61c0e422dc8b541b7548cf33a4ef8302b0f8085",
    url: "https://huggingface.co/leejet/Z-Image-Turbo-GGUF/resolve/c61c0e422dc8b541b7548cf33a4ef8302b0f8085/z_image_turbo-Q4_K.gguf",
    bytes: 3_864_250_304,
    sha256: "14b375ab4f226bc5378f68f37e899ef3c2242b8541e61e2bc1aff40976086fbd",
    license: "Apache-2.0",
};

pub const QWEN3_4B_Q4_K_M: ModelPin = ModelPin {
    id: "qwen3-4b-instruct-2507-q4-k-m",
    file_name: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    revision: "a06e946bb6b655725eafa393f4a9745d460374c9",
    url: "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/a06e946bb6b655725eafa393f4a9745d460374c9/Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    bytes: 2_497_281_120,
    sha256: "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
    license: "Apache-2.0",
};

pub const Z_IMAGE_VAE: ModelPin = ModelPin {
    id: "z-image-turbo-vae",
    file_name: "split_files/vae/ae.safetensors",
    revision: "6fc90a3b1b653e935a0d175e260736de25b84df5",
    url: "https://huggingface.co/Comfy-Org/Z-Image-Turbo/resolve/6fc90a3b1b653e935a0d175e260736de25b84df5/split_files/vae/ae.safetensors",
    bytes: 335_304_388,
    sha256: "afc8e28272cd15db3919bacdb6918ce9c1ed22e96cb12c4d5ed0fba823529e38",
    license: "Apache-2.0",
};

pub const BIREFNET: ModelPin = ModelPin {
    id: "birefnet-swin-l",
    file_name: "model.safetensors",
    revision: "e2bf8e4460fc8fa32bba5ea4d94b3233d367b0e4",
    url: "https://huggingface.co/ZhengPeng7/BiRefNet/resolve/e2bf8e4460fc8fa32bba5ea4d94b3233d367b0e4/model.safetensors",
    bytes: 444_473_596,
    sha256: "9ab37426bf4de0567af6b5d21b16151357149139362e6e8992021b8ce356a154",
    license: "MIT",
};

pub const TRIPOSG_Q8_0: ModelPin = ModelPin {
    id: "triposg-1-5b-q8-0",
    file_name: "TripoSG-1.5B-Q8_0.gguf",
    revision: "40e9349ff62f2270544f1bd11ca7104a9a77c6fe",
    url: "https://huggingface.co/oxide-lab/TripoSG-GGUF/resolve/40e9349ff62f2270544f1bd11ca7104a9a77c6fe/TripoSG-1.5B-Q8_0.gguf",
    bytes: 2_113_981_920,
    sha256: "8ec7486168916da4db6beb5af0bfae5b3db706b6204c16a194ab2d8eacc1ad03",
    license: "MIT",
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn dependency_lock_excludes_mpl_option_ext() {
        let lock = include_str!("../../../Cargo.lock");
        let vendored_manifest = include_str!("../../../vendor/dirs-sys/Cargo.toml");
        assert!(!lock.contains("name = \"option-ext\""));
        assert!(!vendored_manifest.contains("option-ext"));
        assert!(vendored_manifest.contains("license     = \"MIT OR Apache-2.0\""));
    }

    #[test]
    fn manifest_matches_immutable_runtime_pins() {
        let manifest: Value = serde_json::from_str(TEXT_MODEL_MANIFEST).unwrap();
        assert_eq!(manifest["schema"], 1);
        assert_eq!(manifest["app"], "lumislice");
        let models = manifest["models"].as_array().unwrap();
        assert_eq!(models.len(), 3);
        for (entry, pin) in models
            .iter()
            .zip([Z_IMAGE_Q4_K, QWEN3_4B_Q4_K_M, Z_IMAGE_VAE])
        {
            assert_eq!(entry["id"], pin.id);
            assert_eq!(entry["version"], pin.revision);
            assert_eq!(entry["files"][0]["path"], pin.file_name);
            assert_eq!(entry["files"][0]["size"], pin.bytes);
            assert_eq!(entry["files"][0]["sha256"], pin.sha256);
            assert_eq!(entry["files"][0]["mirrors"][0]["url"], pin.url);
            assert_eq!(entry["license"], pin.license);
        }
    }
}
