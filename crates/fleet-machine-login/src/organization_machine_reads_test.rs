use super::*;
use central_storage::{BatchOutcome, ReadOutcome, StatementBatch};
use std::sync::Mutex;

/// Answers reads in order, checking each statement's SQL and recording its arguments.
struct ReadSequence {
    answers: Mutex<Vec<(&'static str, ReadOutcome)>>,
    arguments: Mutex<Vec<Vec<SqlValue>>>,
}

impl ReadSequence {
    fn new(answers: Vec<(&'static str, ReadOutcome)>) -> Self {
        Self {
            answers: Mutex::new(answers),
            arguments: Mutex::new(Vec::new()),
        }
    }

    fn arguments(&self) -> Vec<Vec<SqlValue>> {
        self.arguments.lock().unwrap().clone()
    }

    fn unanswered(&self) -> usize {
        self.answers.lock().unwrap().len()
    }
}

impl CentralStore for ReadSequence {
    async fn read_timed_due_entries(
        &self,
        _: fleet_runtime_ports::DueListQuery,
    ) -> Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn published_alarm(
        &self,
    ) -> Result<Option<central_engine_model::EngineTime>, StoreFailure> {
        panic!("listing machines never reads the physical alarm")
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let mut answers = self.answers.lock().unwrap();
        assert!(
            !answers.is_empty(),
            "unexpected extra read: {}",
            statement.sql
        );
        let (sql, result) = answers.remove(0);
        assert_eq!(statement.sql.trim_end(), sql.trim_end());
        self.arguments.lock().unwrap().push(statement.args);
        Ok(result)
    }

    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("listing machines must never write")
    }
}

const PAGE: &str = include_str!("queries/read_organization_machine_page.sql");
const ALLOWANCES: &str = include_str!("queries/read_machine_page_allowances.sql");

fn id(suffix: u16) -> String {
    format!("019a3dce-2000-7000-8000-{suffix:012x}")
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(value.try_into().unwrap())
}

fn outcome(columns: &[&str], rows: Vec<Vec<SqlValue>>) -> ReadOutcome {
    ReadOutcome {
        columns: columns.iter().map(|&name| name.to_owned()).collect(),
        rows,
    }
}

const MACHINE_COLUMNS: [&str; 7] = [
    "machine_id",
    "label",
    "state",
    "enrollment_generation",
    "created_at",
    "updated_at",
    "enrollment_id",
];

fn machine_row(suffix: u16, state: &str, generation: i64) -> Vec<SqlValue> {
    vec![
        text(&id(suffix)),
        text(&format!("Machine {suffix}")),
        text(state),
        integer(generation),
        text("2030-03-17T17:46:40.000Z"),
        text("2030-03-17T17:46:41.000Z"),
        text(&id(suffix + 100)),
    ]
}

fn allowance_row(machine: u16, workspace: u16, name: Option<&str>) -> Vec<SqlValue> {
    vec![
        text(&id(machine)),
        text(&id(workspace)),
        text("2030-03-17T17:46:42.000Z"),
        name.map_or(SqlValue::Null, text),
    ]
}

const ALLOWANCE_COLUMNS: [&str; 4] = ["machine_id", "workspace_id", "updated_at", "workspace_name"];

#[tokio::test]
async fn a_page_reads_its_machines_then_all_their_allowances_in_one_batch() {
    // Arrange: three machines come back for a page of two, so a next cursor exists.
    let host = ReadSequence::new(vec![
        (
            PAGE,
            outcome(
                &MACHINE_COLUMNS,
                vec![
                    machine_row(1, "enrolled", 2),
                    machine_row(2, "revoked", 1),
                    machine_row(3, "enrolled", 1),
                ],
            ),
        ),
        (
            ALLOWANCES,
            outcome(
                &ALLOWANCE_COLUMNS,
                vec![
                    allowance_row(1, 50, Some("Design")),
                    allowance_row(1, 51, None),
                    allowance_row(2, 52, Some("Ops")),
                ],
            ),
        ),
    ]);
    let after: MachineId = id(0).parse().unwrap();

    // Act
    let page = read_organization_machine_page(
        &host,
        Some(&after),
        2,
        MachineListFilter::All,
        &MachineWorkspaceScope::Every,
    )
    .await
    .unwrap();

    // Assert
    assert_eq!(host.unanswered(), 0, "a page is exactly two reads");
    assert_eq!(
        host.arguments(),
        vec![
            vec![text("all"), text(&id(0)), integer(3)],
            vec![text(&serde_json::to_string(&[id(1), id(2)]).unwrap())],
        ]
    );
    assert_eq!(page.next, Some(id(2).parse().unwrap()));
    assert_eq!(page.machines.len(), 2);
    let first = &page.machines[0];
    assert_eq!(first.machine_id.as_str(), id(1));
    assert_eq!(first.enrollment_id.as_str(), id(101));
    assert_eq!(first.generation.get(), 2);
    assert_eq!(first.label.as_str(), "Machine 1");
    assert_eq!(first.state, MachineState::Enrolled);
    assert_eq!(
        first
            .allowed_workspaces
            .iter()
            .map(|allowance| (
                allowance.workspace_id.as_str(),
                allowance.workspace_name.as_deref()
            ))
            .collect::<Vec<_>>(),
        vec![(id(50).as_str(), Some("Design")), (id(51).as_str(), None)]
    );
    assert_eq!(page.machines[1].state, MachineState::Revoked);
    assert_eq!(page.machines[1].allowed_workspaces.len(), 1);
}

#[tokio::test]
async fn an_empty_page_reads_no_allowances_and_each_filter_binds_its_stored_state() {
    for (filter, stored) in [
        (MachineListFilter::Active, "enrolled"),
        (MachineListFilter::Revoked, "revoked"),
        (MachineListFilter::All, "all"),
    ] {
        // Arrange
        let host = ReadSequence::new(vec![(PAGE, outcome(&MACHINE_COLUMNS, Vec::new()))]);

        // Act
        let page =
            read_organization_machine_page(&host, None, 100, filter, &MachineWorkspaceScope::Every)
                .await
                .unwrap();

        // Assert
        assert!(page.machines.is_empty());
        assert_eq!(page.next, None);
        assert_eq!(
            host.arguments(),
            vec![vec![text(stored), text(""), integer(101)]]
        );
    }
}

#[tokio::test]
async fn corrupt_machine_rows_are_refused_rather_than_coerced() {
    // Arrange
    let mut missing_enrollment = machine_row(1, "enrolled", 1);
    missing_enrollment[6] = SqlValue::Null;
    let mut empty_label = machine_row(1, "enrolled", 1);
    empty_label[1] = text("");
    let mut backwards = machine_row(1, "enrolled", 1);
    backwards[5] = text("2030-03-17T17:46:39.000Z");
    let cases = [
        machine_row(1, "enrolled", 0),
        machine_row(1, "pending", 1),
        missing_enrollment,
        empty_label,
        backwards,
    ];

    for row in cases {
        let host = ReadSequence::new(vec![(PAGE, outcome(&MACHINE_COLUMNS, vec![row.clone()]))]);

        // Act
        let result = read_organization_machine_page(
            &host,
            None,
            100,
            MachineListFilter::All,
            &MachineWorkspaceScope::Every,
        )
        .await;

        // Assert
        assert!(
            matches!(&result, Ok(page) if page.machines.is_empty() && page.skipped.count()==1),
            "{row:?} decoded as {result:?}"
        );
    }
}
