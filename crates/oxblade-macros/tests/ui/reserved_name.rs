use oxblade::Shape;

#[derive(Shape)]
struct Data {
    #[serde(rename = "__oxblade_trust")]
    ordinary: String,
}

fn main() {}
