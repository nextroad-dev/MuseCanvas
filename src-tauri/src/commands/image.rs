//! RE02 · 蒙版重绘、扩图、裁剪、放大、抠图与参数复用测试模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod e02 {
    #[test]
    fn regression_png_header_validation_baseline_accepts_known_2x2_png() {
        let png: Vec<u8> = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=",
        )
        .unwrap();
        let info = crate::export::format::validate_png_bytes(&png).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
    }

    #[test]
    fn gap_image_editing_commands_mask_outpaint_crop_upscale_matting() {
        let lib_prod = include_str!("../lib.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            lib_prod.contains("image_edit_apply") && lib_prod.contains("image_capabilities_get"),
            "RE02 gap: commands/image.rs 尚未实现并注册蒙版重绘/扩图/裁剪/放大/抠图与能力声明命令"
        );
    }
}
