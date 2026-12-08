import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-14',
  title: 'Header-first sign-in 429 and transient 5xx backoff hardening',
  destination: {
    page: 'program-design.html',
    fragment: 'auth-5xx-flow',
  },
  scope: {
    needs: ['U14'],
    rules: ['R46'],
    issues: [
      {
        id: 'signin-transient-5xx-backoff-hardening',
        title: 'Classify 429 and transient 500/502/503/504 as Unavailable before body-size or JSON decode in SignInClient and sign_in_answers',
      },
    ],
    verificationChecks: ['V14'],
  },
});
