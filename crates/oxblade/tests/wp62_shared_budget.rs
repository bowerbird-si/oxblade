#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    future::{Future, poll_fn},
    pin::pin,
    sync::Barrier,
    task::{Context, Poll, Waker},
    thread,
};

use oxblade::{
    engine::{Environment, Limits, Options, RenderBudget, RequestContext, SharedBudget},
    error::ErrorKind,
    loader::{Loader, MemoryLoader},
    value::{Value, ValueMap},
};

fn request(shared: &SharedBudget) -> RequestContext<'static> {
    RequestContext::default().with_budget(RenderBudget::from_shared(shared))
}

fn render(
    env: &Environment<impl Loader>,
    view: &str,
    request: &RequestContext<'_>,
) -> oxblade::error::Result<String> {
    let data = ValueMap::from([("items".into(), Value::List(vec![Value::Int(1)]))]);
    env.render_layers(view, [data], request, None)
}

#[test]
fn two_local_roots_race_on_exactly_one_output_allowance() {
    const ALLOWANCE: usize = 8192;
    for _ in 0..32 {
        let shared = SharedBudget::new(Limits::default().with_output(ALLOWANCE));
        let start = Barrier::new(2);
        let successes = thread::scope(|scope| {
            let worker = || {
                let budget = RenderBudget::from_shared(&shared);
                start.wait();
                let mut successes = 0;
                loop {
                    match budget.charge_output(1) {
                        Ok(()) => successes += 1,
                        Err(err) => {
                            assert_eq!(err.kind, ErrorKind::Limit);
                            assert_eq!(budget.remaining_output(), 0);
                            break successes;
                        }
                    }
                }
            };
            let first = scope.spawn(worker);
            let second = scope.spawn(worker);
            first.join().unwrap() + second.join().unwrap()
        });
        assert_eq!(successes, ALLOWANCE);
        assert!(RenderBudget::from_shared(&shared).charge_output(1).is_err());
    }
}

fn assert_send_sync<T: Send + Sync>() {}

fn drive(future: impl Future<Output = usize> + Send) -> usize {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Pending);
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
    }
}

async fn yield_once() {
    let mut yielded = false;
    poll_fn(|cx| {
        if std::mem::replace(&mut yielded, true) {
            Poll::Ready(())
        } else {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}

async fn run_roots(shared: SharedBudget, template: &'static str, expected: &'static str) -> usize {
    let mut successes = 0;
    loop {
        yield_once().await;
        // Only the shared handle, not the environment or local budget, lives
        // through suspension.
        let result = {
            let env = Environment::builder(MemoryLoader::new().view("page", template)).build();
            render(&env, "page", &request(&shared))
        };
        match result {
            Ok(output) => {
                assert_eq!(output, expected);
                successes += 1;
                assert!(successes <= 64, "new roots replenished the shared budget");
            }
            Err(err) => {
                assert_eq!(err.kind, ErrorKind::Limit);
                return successes;
            }
        }
    }
}

#[test]
fn synchronous_renders_across_awaits_and_threads_exhaust_each_meter() {
    assert_send_sync::<SharedBudget>();
    for (limits, template, expected, min_successes) in [
        (Limits::default().with_output(64), "x", "x", 64),
        (
            Limits::default().with_iterations(64),
            "@let(mut n = 0)@while(n < 1)@code(n += 1;)@endwhile",
            "",
            64,
        ),
        (
            Limits::default().with_expansion(64),
            "@for(i in items)@endfor",
            "",
            64,
        ),
        // `{{ 1 }}` performs two separate 1-unit work debits (evaluate + echo).
        // Because failed renders do not refund debited work, two threads racing on
        // the final 2 units can each take 1 and both fail on their second debit,
        // exhausting the 128-unit pool after 63 completed renders instead of 64.
        (Limits::default().with_work(128), "{{ 1 }}", "1", 63),
    ] {
        let shared = SharedBudget::new(limits);
        let first = shared.clone();
        let second = shared.clone();
        let successes = thread::scope(|scope| {
            let first = scope.spawn(|| drive(run_roots(first, template, expected)));
            let second = scope.spawn(|| drive(run_roots(second, template, expected)));
            first.join().unwrap() + second.join().unwrap()
        });
        assert!(
            (min_successes..=64).contains(&successes),
            "{template}: expected {min_successes}..=64 successes, got {successes}"
        );
        if min_successes < 64 {
            assert_eq!(RenderBudget::from_shared(&shared).remaining_work(), 0);
        }
        assert_eq!(drive(run_roots(shared, template, expected)), 0);
    }
}

#[test]
fn child_and_grandchild_cannot_widen_their_ceiling_or_reset_the_pool() {
    let shared = SharedBudget::new(Limits::default().with_output(10));
    let parent = RenderBudget::from_shared(&shared);
    parent.charge_output(2).unwrap();
    let grandchild = Environment::builder(MemoryLoader::new().view("page", "YY")).build();
    let child = Environment::builder(MemoryLoader::new().view("page", "{{ 'xx' }}@nested()"))
        .options(Options::default().with_limits(Limits::default().with_output(3)))
        .directive_fn("nested", move |_, _, cx| {
            let mut request = cx.request().clone();
            let budget = request.budget.as_ref().unwrap();
            assert_eq!(budget.remaining_output(), 1);
            request.budget = Some(budget.with_ceiling(Limits::default()).with_extension(42_u8));
            // No allowance is returned on errors, but the rejected grandchild
            // debit must not spend any of the original pool.
            render(&grandchild, "page", &request).map(drop)
        })
        .unwrap()
        .build();
    let request = RequestContext::default().with_budget(parent.clone());
    let err = render(&child, "page", &request).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert!(err.message.contains("output limit"));
    assert_eq!(parent.remaining_output(), 6);

    let sibling = RenderBudget::from_shared(&shared);
    assert!(sibling.charge_output(7).is_err());
    assert_eq!(sibling.remaining_output(), 6);
    sibling.charge_output(6).unwrap();
    assert!(parent.charge_output(1).is_err());
    assert_eq!(RenderBudget::from_shared(&shared).remaining_output(), 0);
}

#[test]
fn active_depth_is_local_to_each_synchronous_chain() {
    let shared = SharedBudget::new(Limits::default().with_depth(1));
    let nested = Environment::builder(MemoryLoader::new().view("page", "")).build();
    let independent = shared.clone();
    let root = Environment::builder(MemoryLoader::new().view("page", "@probe()"))
        .directive_fn("probe", move |_, out, cx| {
            let independent = independent.clone();
            let worker = thread::spawn(move || {
                let env = Environment::builder(MemoryLoader::new().view("page", "y")).build();
                render(&env, "page", &request(&independent)).unwrap()
            });
            assert_eq!(worker.join().unwrap(), "y");
            let err = render(&nested, "page", cx.request()).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Limit);
            assert!(err.message.contains("depth limit"));
            out.raw("x")
        })
        .unwrap()
        .build();
    assert_eq!(render(&root, "page", &request(&shared)).unwrap(), "x");
}
