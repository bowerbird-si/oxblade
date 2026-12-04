use oxblade::Shape;

#[derive(Shape)]
#[serde(tag = "kind")]
enum Kind {
    Known,
    #[serde(other)]
    Unknown,
}

fn main() {}
