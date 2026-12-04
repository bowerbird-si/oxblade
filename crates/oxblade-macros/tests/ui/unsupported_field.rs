use oxblade::Shape;

#[derive(Shape)]
struct Data {
    #[serde(getter = "read_value")]
    value: u8,
}

fn main() {}
