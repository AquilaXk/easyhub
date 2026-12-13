use super::*;

/// `_estimateValueBytes` of a JSON value as Node holds it parsed: what [`symbol_bytes`] and [`call_bytes`] count directly.
fn js_value(value: &serde_json::Value) -> u64 {
    match value {
        serde_json::Value::Null => 0,
        serde_json::Value::Bool(_) => 4,
        serde_json::Value::Number(_) => 8,
        serde_json::Value::String(s) => js_str(s),
        serde_json::Value::Array(items) => 24 + items.iter().map(|v| 8 + js_value(v)).sum::<u64>(),
        serde_json::Value::Object(map) => 48 + map.iter().map(|(k, v)| 8 + js_str(k) + js_value(v)).sum::<u64>(),
    }
}

/// The counted sizes are the sizes of the serialized values, member for member.
#[test]
fn a_symbol_and_a_call_measure_as_their_serialized_values() {
    let of = |value: serde_json::Value| js_value(&value);
    let mut symbol = easyhub_graph::outline::SymbolInfo {
        name: "읽기".into(),
        kind: "function",
        start_line: 3,
        end_line: 9,
        start_col: 1,
        end_col: 2,
        exported: false,
        sig: String::new(),
        parent: String::new(),
    };
    assert_eq!(symbol_bytes(&Sym::from(&symbol)), of(serde_json::to_value(&symbol).unwrap()));
    symbol.exported = true;
    symbol.sig = "pub fn 읽기(path: &Path) -> io::Result<String>".into();
    symbol.parent = "Store".into();
    assert_eq!(symbol_bytes(&Sym::from(&symbol)), of(serde_json::to_value(&symbol).unwrap()));
    for (recv, in_symbol, kind) in [("", "", "call"), ("self.store", "Store", "method"), ("", "main", "new")] {
        let call = CallInfo { name: "open😀".into(), line: 12, col: 4, end_col: 9, kind, recv: recv.into(), in_symbol: in_symbol.into() };
        assert_eq!(call_bytes(&call), of(serde_json::to_value(&call).unwrap()));
    }
}
