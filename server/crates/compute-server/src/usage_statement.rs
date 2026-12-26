use serde_json::Value;

const COLUMNS: &str = "statement_version,job_id,job_name,attempt_id,assigned_at_utc,workload,account_role,attempt_state,cpu_seconds,allocated_gpus,meter,funding_asset,cpu_rate_micro_units_per_second,hold_state,reserved_micro_units,released_micro_units,settlement_asset,settled_micro_units,machine_id,machine_name";

pub(crate) fn csv(rows: &[Value]) -> String {
    let mut output = String::from(COLUMNS);
    output.push_str("\r\n");
    for row in rows {
        let field = |key: &str| row[key].as_str().unwrap_or_default();
        let asset = row["tariff"]["asset"].as_str().unwrap_or_default();
        let role = field("role");
        let hold = field("hold_state");
        let settled = hold == "settled";
        let settlement_asset = match (settled, role, asset) {
            (true, "provider", "purchased-usd") => "provider-payable-usd",
            (true, _, asset) => asset,
            _ => "",
        };
        let cpu_seconds = row["cpu_us"]
            .as_u64()
            .map(|micros| format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000));
        let gpus = row["resources"]["gpus"].as_u64().map(|n| n.to_string());
        let rate = row["tariff"]["cpu_rate"].as_u64().map(|n| n.to_string());
        let values = [
            "1",
            field("job"),
            field("job_label"),
            field("attempt"),
            field("issued"),
            field("workload"),
            role,
            field("state"),
            cpu_seconds.as_deref().unwrap_or_default(),
            gpus.as_deref().unwrap_or_default(),
            row["tariff"]["meter"].as_str().unwrap_or_default(),
            asset,
            rate.as_deref().unwrap_or_default(),
            hold,
            field("reserved_base_units"),
            field("released_base_units"),
            settlement_asset,
            if settled {
                field("charge_base_units")
            } else {
                ""
            },
            field("machine_id"),
            field("machine_label"),
        ];
        for (index, value) in values.into_iter().enumerate() {
            if index > 0 {
                output.push(',');
            }
            write_field(&mut output, value);
        }
        output.push_str("\r\n");
    }
    output
}

fn write_field(output: &mut String, value: &str) {
    output.push('"');
    // Make formula prefixes inert if an exported field is opened in a spreadsheet.
    if value.starts_with(['\t', '\r', '\n']) || value.trim_start().starts_with(['=', '+', '-', '@'])
    {
        output.push('\'');
    }
    for ch in value.chars() {
        if ch == '"' {
            output.push('"');
        }
        output.push(ch);
    }
    output.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreadsheet_cells_are_quoted_and_formula_prefixes_are_text() {
        let mut cell = String::new();
        write_field(&mut cell, "  =1+1");
        assert_eq!(cell, "\"'  =1+1\"");
        cell.clear();
        write_field(&mut cell, "label, \"quoted\"");
        assert_eq!(cell, "\"label, \"\"quoted\"\"\"");
    }

    #[test]
    fn provider_payable_and_unknown_measurements_remain_distinct() {
        let statement = csv(&[serde_json::json!({
            "role": "provider",
            "tariff": {"asset": "purchased-usd", "meter": "cpu-v2", "cpu_rate": 9},
            "hold_state": "settled",
            "charge_base_units": "9007199254740993",
            "resources": {"gpus": 0},
        })]);
        let row = statement.lines().nth(1).unwrap();
        assert!(row.contains(",\"provider\",\"\",\"\",\"0\",\"cpu-v2\",\"purchased-usd\""));
        assert!(row.ends_with(",\"provider-payable-usd\",\"9007199254740993\",\"\",\"\""));
    }
}
