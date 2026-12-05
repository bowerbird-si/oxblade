#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use laravel::auth::{Authorizable, policy};
use laravel::url::RouteParam;
use oxblade_laravel::{Abilities, ability};
use serde_json::json;

struct User {
    id: u32,
    admin: bool,
}

impl Authorizable for User {}

struct Post {
    slug: &'static str,
    author: u32,
}

impl RouteParam for Post {
    fn to_route_param(&self) -> String {
        self.slug.to_owned()
    }
}

struct PostPolicy;

#[policy]
impl PostPolicy {
    fn before(user: &User) -> Option<bool> {
        user.admin.then_some(true)
    }

    pub fn edit(user: &User, post: &Post) -> bool {
        user.id == post.author
    }

    pub async fn delete(user: &User, post: &Post) -> laravel::Result<bool> {
        if post.slug == "unavailable" {
            return Err(std::io::Error::other("policy failed").into());
        }
        Ok(user.id == post.author)
    }

    pub fn create(user: &User) -> bool {
        user.id != 0
    }
}

#[tokio::test]
async fn snapshots_keep_denials_and_report_unchecked_models() {
    let user = User {
        id: 1,
        admin: false,
    };
    let posts = [
        Post {
            slug: "first",
            author: 1,
        },
        Post {
            slug: "second",
            author: 2,
        },
    ];
    let snapshot = Abilities::for_user(&user)
        .check("edit", PostPolicy::edit, &posts)
        .await
        .unwrap()
        .check("delete", PostPolicy::delete, &posts)
        .await
        .unwrap()
        .check_global("create", PostPolicy::create)
        .await
        .unwrap()
        .finish();
    assert!(snapshot.allows("edit", "first").unwrap());
    assert!(!snapshot.allows("edit", "second").unwrap());
    assert!(snapshot.allows("edit", "missing").is_err());

    let json_data = serde_json::to_value(snapshot).unwrap();
    assert_eq!(
        json_data,
        json!({
            "create": {"global": true, "subjects": {}},
            "delete": {"first": true, "second": false},
            "edit": {"first": true, "second": false},
        })
    );
    assert!(!ability(&json_data, "delete", "second").unwrap());
    assert!(ability(&json_data, "missing", "first").is_err());
}

#[tokio::test]
async fn framework_before_callbacks_and_policy_errors_are_preserved() {
    let admin = User { id: 1, admin: true };
    let user = User {
        id: 1,
        admin: false,
    };
    let posts = [Post {
        slug: "unavailable",
        author: 2,
    }];

    let allowed = Abilities::for_user(&admin)
        .check("delete", PostPolicy::delete, &posts)
        .await
        .unwrap()
        .finish();
    assert!(allowed.allows("delete", "unavailable").unwrap());
    let failed = Abilities::for_user(&user)
        .check("delete", PostPolicy::delete, &posts)
        .await;
    assert!(matches!(failed, Err(error) if error.to_string() == "policy failed"));
}
