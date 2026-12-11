use crate::{
    DeviceRecord, Error, Id, PAIRING_LIFETIME_SECONDS, PairingApproval, PairingContext,
    PairingPhase, PairingRole, PairingTranscript, PairingValue, PairingView, SessionIdentity,
    UuidV4, VerifiedLog, pairing_evidence::confirmation_bytes, verify::verify_signature,
};

/// Validates the phases of one live attempt without handling HPKE plaintext.
/// The store owns lifetime, fences, cuts, immutable IDs and transactional writes.
pub struct PairingMailbox {
    view: PairingView,
    transcript: PairingTranscript,
    phases: [Option<PairingValue>; 6],
    poisoned: bool,
}

impl PairingMailbox {
    /// Call under the current published copy and check service eligibility for
    /// both devices. Save the returned context with the newly reserved ID.
    pub fn open(
        log: &VerifiedLog,
        caller: SessionIdentity,
        approver: UuidV4,
        recipient: DeviceRecord,
        attempt: Id,
        now: u64,
    ) -> Result<Self, Error> {
        if caller.account != log.scope().account || caller.device != recipient.device {
            return Err(Error::PairingRoleMismatch);
        }
        let approver = *log.device(approver).ok_or(Error::PairingRoleMismatch)?;
        let view = PairingView {
            scope: *log.scope(),
            context: PairingContext {
                attempt,
                expires: now
                    .checked_add(PAIRING_LIFETIME_SECONDS)
                    .ok_or(Error::PairingStopped)?,
                pin: log.tip().1,
                epoch: log.record().epoch,
                recovery_generation: log.record().generation,
                approver,
                recipient,
            },
        };
        log.check_pairing_view(&view)?;
        Self::new(view)
    }

    /// Reconstruct only a pending mailbox; replay stored phases in phase order.
    pub fn new(view: PairingView) -> Result<Self, Error> {
        Ok(Self {
            view,
            transcript: PairingTranscript::new(view)?,
            phases: Default::default(),
            poisoned: false,
        })
    }

    pub fn view(&self) -> &PairingView {
        &self.view
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub(crate) fn approval(&self) -> Option<&PairingApproval> {
        match &self.phases[PairingPhase::Grant as usize] {
            Some(PairingValue::Grant(grant)) if !self.poisoned => Some(grant.approval()),
            _ => None,
        }
    }

    /// Also require a pending attempt, current copy, no cut and eligible,
    /// unfenced roles at the service boundary before reading or writing.
    pub fn check_live(
        &self,
        log: &VerifiedLog,
        caller: SessionIdentity,
        now: u64,
    ) -> Result<PairingRole, Error> {
        if self.poisoned || now >= self.view.context.expires {
            return Err(Error::PairingStopped);
        }
        log.check_pairing_view(&self.view)?;
        if caller.account != self.view.scope.account {
            return Err(Error::PairingRoleMismatch);
        }
        if caller.device == self.view.context.approver.device {
            Ok(PairingRole::Approver)
        } else if caller.device == self.view.context.recipient.device {
            Ok(PairingRole::Recipient)
        } else {
            Err(Error::PairingRoleMismatch)
        }
    }

    /// Check the attempt selected by the request before calling. Persist a
    /// poisoned attempt even when this write returns a conflict or bad opening.
    pub fn record(
        &mut self,
        log: &VerifiedLog,
        caller: SessionIdentity,
        now: u64,
        phase: PairingPhase,
        value: PairingValue,
    ) -> Result<(), Error> {
        use PairingPhase as P;
        let role = self.check_live(log, caller, now)?;
        if role != phase.sender() {
            return Err(Error::PairingRoleMismatch);
        }
        if let Some(prior) = &self.phases[phase as usize] {
            if prior == &value {
                return Ok(());
            }
            self.poisoned = true;
            return Err(Error::PairingPhaseConflict);
        }
        match (phase, &value) {
            (
                P::ApproverCommitment | P::RecipientCommitment,
                PairingValue::Commitment(commitment),
            ) => {
                self.transcript
                    .record_commitment(&self.view, role, caller.device, *commitment)?;
            }
            (P::ApproverSalt | P::RecipientSalt, PairingValue::Salt(salt)) => {
                if self.phases[..2].iter().any(Option::is_none) {
                    return Err(Error::PairingPhaseOutOfOrder);
                }
                if let Err(error) =
                    self.transcript
                        .record_opening(&self.view, role, caller.device, *salt)
                {
                    self.poisoned = true;
                    return Err(error);
                }
            }
            (P::Confirmation, PairingValue::Confirmation(signature)) => {
                let comparison = self
                    .transcript
                    .comparison()
                    .ok_or(Error::PairingPhaseOutOfOrder)?;
                verify_signature(
                    &self.view.context.recipient.signing_key,
                    &confirmation_bytes(
                        &self.view.scope,
                        &self.view.context,
                        &comparison.transcript_hash(),
                    ),
                    signature,
                )?;
            }
            (P::Grant, PairingValue::Grant(grant)) => {
                let Some(PairingValue::Confirmation(confirmation)) =
                    &self.phases[P::Confirmation as usize]
                else {
                    return Err(Error::PairingPhaseOutOfOrder);
                };
                let comparison = self
                    .transcript
                    .comparison()
                    .ok_or(Error::PairingPhaseOutOfOrder)?;
                let route = &grant.approval().route;
                if route.context != self.view.context
                    || route.transcript != comparison.transcript_hash()
                    || route.confirmation != *confirmation
                {
                    return Err(Error::PairingViewMismatch);
                }
                grant.verify(&self.view.scope)?;
            }
            _ => return Err(Error::InvalidCbor),
        }
        self.phases[phase as usize] = Some(value);
        Ok(())
    }

    pub fn read(
        &self,
        log: &VerifiedLog,
        caller: SessionIdentity,
        now: u64,
        phase: PairingPhase,
    ) -> Result<Option<&PairingValue>, Error> {
        let role = self.check_live(log, caller, now)?;
        if phase == PairingPhase::Grant && role != PairingRole::Recipient {
            return Err(Error::PairingRoleMismatch);
        }
        Ok(self.phases[phase as usize].as_ref())
    }
}
