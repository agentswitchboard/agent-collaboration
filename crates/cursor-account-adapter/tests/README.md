# Cursor account adapter

The integration target checks profile isolation, exclusive locks, sealed API keys
and cancellation during session startup on private fixture roots. Probes compare the
observed principal with the profile's local digest, including a changed account
and missing principal slot. Launch checks cover explicit caller authorization,
the ambient home, and symlinked skill roots.

Unit tests cover provider responses, API key validation and redaction, and
dispatch after a session restart. No user profile or live provider is required.
