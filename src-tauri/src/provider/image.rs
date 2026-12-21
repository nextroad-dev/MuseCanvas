//! RE01 · 原生图片生成、参考图授权与多候选测试模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod e01 {
    use crate::contract::ArtifactType;
    use std::str::FromStr;

    #[test]
    fn regression_existing_six_artifact_types_parse() {
        for raw in ["markdown", "code", "html", "svg", "chart", "composition"] {
            assert!(ArtifactType::from_str(raw).is_ok(), "legacy type {raw} must remain valid");
        }
    }

    #[test]
    fn gap_image_artifact_type_and_provider_image_generation_adapter() {
        assert!(
            ArtifactType::from_str("image").is_ok(),
            "RE01 gap: ArtifactType 枚举尚未包含 Image 类型以支持原生图片生成、参考图授权与多候选入库存版"
        );
    }
}
