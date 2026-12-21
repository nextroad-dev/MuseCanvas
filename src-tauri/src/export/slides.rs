//! RE06 · 演示文稿 PDF 与可编辑 PPTX 导出测试模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod e06 {
    use crate::contract::ArtifactExportMode;

    #[test]
    fn gap_editable_ooxml_pptx_export_mode_and_generator() {
        assert!(
            serde_json::from_str::<ArtifactExportMode>("\"pptx\"").is_ok(),
            "RE06 gap: ArtifactExportMode 尚未包含 Pptx 模式，且 export/slides.rs 尚未实现原生可编辑 OOXML PPTX（文本框/形状/备注/字体映射与栅格化预警）"
        );
    }
}
