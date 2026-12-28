use super::*;
use collaboration_central_conformance::thread_post_join_scenarios::{
    ThreadCaller, ThreadPostHost, check_thread_post_join,
};

struct TokioThreads {
    fixture: Fixture,
    poster: collaboration_central_core::WorkspaceCaller,
}

impl ThreadPostHost for TokioThreads {
    async fn call(
        &self,
        caller: ThreadCaller,
        request: u32,
        operation: m::WorkspaceOperation,
    ) -> m::WorkspaceReply {
        let caller = match caller {
            ThreadCaller::Creator => &self.fixture.caller,
            ThreadCaller::Poster => &self.poster,
        };
        call(
            &self.fixture.host,
            caller,
            Some(self.fixture.workspace.clone()),
            request,
            operation,
        )
        .await
    }

    async fn inspect(&self, sql: &'static str, args: Vec<SqlValue>) -> Vec<Vec<SqlValue>> {
        let central = self
            .fixture
            .host
            .central(self.fixture.caller.organization_id())
            .await
            .unwrap();
        central
            .runtime()
            .inspect_workspace(&self.fixture.workspace, Statement { sql, args })
            .await
            .unwrap()
            .rows
    }
}

#[tokio::test]
async fn a_session_s_post_joins_the_thread_in_the_same_step_and_a_refused_post_does_not() {
    let fixture = Fixture::new().await;
    let mut address = session(&fixture.caller);
    address.session_id = "thread-post-join".to_owned().try_into().unwrap();
    let (poster, actor) = fixture
        .bind_fixture_session(address, &fixture.workspace)
        .await;
    let threads = TokioThreads { fixture, poster };

    let result = check_thread_post_join(&threads, &actor).await;

    threads.fixture.host.close().await;
    result.unwrap();
}
