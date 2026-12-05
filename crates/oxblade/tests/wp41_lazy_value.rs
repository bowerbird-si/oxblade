#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

use oxblade::{
    engine::Environment,
    error::Result,
    loader::MemoryLoader,
    render::components::MethodReceiver,
    value::{Object, Value, ValueMap},
};

#[derive(Debug, serde::Deserialize)]
struct Cart {
    subtotal: i64,
    #[serde(skip)]
    calls: Rc<Cell<usize>>,
}

#[oxblade::methods]
impl Cart {
    #[oxblade::expose]
    fn total(&self) -> i64 {
        self.calls.set(self.calls.get() + 1);
        self.subtotal + 5
    }
}

#[derive(Debug)]
struct ComputedTotal {
    cart: Cart,
    memo: OnceCell<Result<Value<'static>>>,
}

impl ComputedTotal {
    fn value(&self) -> &Result<Value<'static>> {
        self.memo.get_or_init(|| self.cart.invoke("total", &[]))
    }
}

impl Object<'static> for ComputedTotal {
    fn type_name(&self) -> &'static str {
        "computed total"
    }

    fn underlying(&self) -> Option<&Value<'static>> {
        self.value().as_ref().ok()
    }

    fn display(&self) -> Result<String> {
        self.value().as_ref().map_err(Clone::clone)?.display()
    }
}

#[test]
fn a_package_can_bind_a_lazy_memoized_value_for_a_render() {
    let calls = Rc::new(Cell::new(0));
    let view_data = |subtotal| {
        ValueMap::from([(
            "total".into(),
            Value::object(ComputedTotal {
                cart: Cart {
                    subtotal,
                    calls: Rc::clone(&calls),
                },
                memo: OnceCell::new(),
            }),
        )])
    };
    let env = Environment::builder(MemoryLoader::new()).build();
    let source = "{{ total }}|{{ total + 1 }}|{{ total }}";
    assert_eq!(
        env.render_str("@if(false){{ total }}@endif", view_data(10))
            .unwrap(),
        ""
    );
    assert_eq!(calls.get(), 0);
    assert_eq!(env.render_str(source, view_data(10)).unwrap(), "15|16|15");
    assert_eq!(calls.get(), 1);
    assert_eq!(env.render_str(source, view_data(20)).unwrap(), "25|26|25");
    assert_eq!(calls.get(), 2);
}
