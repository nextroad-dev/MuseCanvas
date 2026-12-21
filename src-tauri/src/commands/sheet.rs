//! RE03 · CSV/XLSX 表格编辑、筛选统计与透视测试模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod e03 {
    use crate::contract::ArtifactType;
    use std::str::FromStr;

    #[test]
    fn regression_csv_parser_handles_cjk_quoted_commas_and_empty_cells() {
        let csv = "区域,产品,销售额,备注\n华东,\"A, 旗舰版\",120,\"正常\"\n华东,\"B 标准版\",80,\n华南,\"A, 旗舰版\",200,\"=CMD|' /C calc'!A0\"\n华南,\"B 标准版\",50,\"含\"\"引号\"\"\"\n";
        let (rows, _cells) = crate::attachments::parse_csv::parse_records(csv, ',', None).unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].len(), 4);
        assert_eq!(rows[1][1], "A, 旗舰版");
        assert_eq!(rows[2][3], "");
        assert_eq!(rows[4][3], "含\"引号\"");
    }

    #[test]
    fn gap_sheet_artifact_type_and_workbook_pivot_commands() {
        assert!(
            ArtifactType::from_str("sheet").is_ok(),
            "RE03 gap: ArtifactType 尚未包含 Sheet 表格作品类型，且 commands/sheet.rs 尚未实现单元格编辑、透视汇总、双格式回读与公式注入防护"
        );
    }
}
