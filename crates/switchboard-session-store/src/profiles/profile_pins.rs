use super::{
    PinAddress, ProviderOperationStore, ProviderOperationStoreError, SessionRef, TransactionStart,
    account_profile_pin,
};
impl ProviderOperationStore {
    pub async fn account_profile_pin(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<uuid::Uuid>, ProviderOperationStoreError> {
        account_profile_pin::read_pin(self.connection_mut().await?, PinAddress::Provider(target))
            .await
    }

    pub async fn account_profile_pin_by_central_session(
        &mut self,
        central_session_id: uuid::Uuid,
    ) -> Result<Option<uuid::Uuid>, ProviderOperationStoreError> {
        account_profile_pin::read_pin(
            self.connection_mut().await?,
            PinAddress::Central(central_session_id),
        )
        .await
    }

    pub async fn pin_account_profile_if_absent(
        &mut self,
        target: &SessionRef,
        profile_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, ProviderOperationStoreError> {
        self.pin_once(PinAddress::Provider(target), profile_id)
            .await
    }

    pub async fn pin_account_profile_by_central_session_if_absent(
        &mut self,
        central_session_id: uuid::Uuid,
        profile_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, ProviderOperationStoreError> {
        self.pin_once(PinAddress::Central(central_session_id), profile_id)
            .await
    }

    async fn pin_once(
        &mut self,
        address: PinAddress<'_>,
        profile_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, ProviderOperationStoreError> {
        match address {
            PinAddress::Provider(target) => {
                self.note_binding_write(&String::from(target.session_id.clone()))
            }
            PinAddress::Central(id) => {
                let central = id.to_string();
                if let Some(session) = sqlx::query_scalar!("SELECT target_session_id FROM provider_session_records WHERE central_session_id = ?", central)
                    .fetch_optional(self.connection_mut().await?).await? {
                    self.note_binding_write(&session);
                }
            }
        }
        let mut transaction = self.transaction(TransactionStart::Immediate).await?;
        let winner = account_profile_pin::pin_once(&mut transaction, address, profile_id).await?;
        transaction.commit().await?;
        Ok(winner)
    }
}
