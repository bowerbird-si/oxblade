use oxblade::Shape;

#[derive(Shape)]
#[serde(from = "String")]
struct Converted(u8);

fn main() {}
