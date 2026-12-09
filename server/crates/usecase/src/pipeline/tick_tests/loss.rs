//! Потери работы (#1980): транспортный класс отделяется от GitHub-мутаций.

use super::fixtures::{task, usecase};
use crate::error::UsecaseError;
use crate::pipeline::tick::TickOutcome;
use crate::ports::PrState;
use uwuwu_domain::Status;

#[test]
fn transport_action_failure_is_counted_as_work_loss() {
    let (usecase, _board, _sessions, _prs) = usecase(vec![], PrState::Missing);
    let row = task(42, Status::InProgress);
    let mut out = TickOutcome::default();

    let error = usecase.log_action_failed(
        &mut out,
        &row,
        UsecaseError::ExecutorTransport("message: transport error".into()),
    );

    assert!(error.is_executor_transport());
    assert_eq!(out.transport_losses, 1);
    assert_eq!(out.transport_loss_rows, vec![42]);
}

#[test]
fn board_mutation_failure_is_not_counted_as_work_loss() {
    let (usecase, _board, _sessions, _prs) = usecase(vec![], PrState::Missing);
    let row = task(42, Status::InProgress);
    let mut out = TickOutcome::default();

    usecase.log_action_failed(
        &mut out,
        &row,
        UsecaseError::Board("set_session: HTTP 500".into()),
    );

    assert_eq!(
        out.transport_losses, 0,
        "GitHub-мутация — не транспортная потеря работы"
    );
    assert!(out.transport_loss_rows.is_empty());
}
