//! RE05 · 演示文稿缩略图排序、主题备注讲稿、播放与单页重做测试模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod e05 {
    use crate::contract::ArtifactType;
    use std::str::FromStr;

    #[test]
    fn gap_slides_artifact_type_and_single_slide_redo_commands() {
        assert!(
            ArtifactType::from_str("slides").is_ok(),
            "RE05 gap: ArtifactType 尚未包含 Slides 演示文稿作品类型，且 commands/slides.rs 尚未实现缩略图排序备注跟随、讲稿隐藏播放与单页重做哈希隔离"
        );
    }
}
