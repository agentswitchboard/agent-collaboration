use axum::{
    Router,
    extract::Request,
    http::HeaderValue,
    middleware::{self, Next},
};
pub(super) fn attach(router: Router) -> Router {
    let epoch = HeaderValue::from_str(&uuid::Uuid::now_v7().to_string())
        .unwrap_or_else(|_| HeaderValue::from_static("unknown"));
    router.layer(middleware::from_fn(move |request: Request, next: Next| {
        let epoch = epoch.clone();
        async move {
            let mut response = next.run(request).await;
            response.headers_mut().insert("x-router-boot-epoch", epoch);
            response
        }
    }))
}
