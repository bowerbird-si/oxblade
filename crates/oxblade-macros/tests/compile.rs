#[test]
fn shape_derives_report_wire_contract_errors() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}
