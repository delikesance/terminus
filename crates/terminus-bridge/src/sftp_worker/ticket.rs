//! A transfer is counted from the moment it is asked for until its job is
//! gone, however it goes: done, skipped, or dropped with a dead worker.

use super::*;

pub(super) struct JobTicket {
    cancel: Arc<CancelToken>,
    /// A cancel after this stamp skips the job.
    pub(super) epoch: u64,
}

impl JobTicket {
    /// `Some` for the commands that become a transfer job.
    pub(super) fn for_command(
        cmd: &SftpCommand,
        cancel: &Arc<CancelToken>,
    ) -> Option<Self> {
        matches!(
            cmd,
            SftpCommand::Transfer { .. } | SftpCommand::TransferFolder { .. }
        )
        .then(|| Self {
            epoch: cancel.job_queued(),
            cancel: cancel.clone(),
        })
    }
}

impl Drop for JobTicket {
    fn drop(&mut self) {
        self.cancel.job_done();
    }
}
