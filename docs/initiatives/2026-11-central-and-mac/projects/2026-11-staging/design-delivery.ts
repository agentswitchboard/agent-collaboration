import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import centralOnCloudflare from './deliverables/del-01-central-on-cloudflare-staging.ts';
import centralOnSecondMac from './deliverables/del-02-central-on-the-second-mac.ts';
import bothPairsAccepted from './deliverables/del-03-both-pairs-accepted.ts';
import stagingCloudflarePair from './deliverables/del-06-staging-cloudflare-pair.ts';
import stagingTokioPair from './deliverables/del-04-staging-tokio-pair.ts';
import signInValuesForCentral from './deliverables/del-05-sign-in-values-for-central.ts';
import stagingChecksThatAgentsRun from './deliverables/del-07-staging-checks-that-agents-run-without.ts';
import selfHostedPairOneCommand from './deliverables/del-08-self-hosted-pair-one-command.ts';
import stagingTurnstileOffOption from './deliverables/del-09-staging-turnstile-off-option.ts';

export default defineDelivery(
  design,
  [
    { deliverable: centralOnCloudflare, blockedBy: ['central-foundation/DEL-02', 'central-foundation/DEL-03', 'central-foundation/DEL-18'] },
    // Central on the second Mac is started with sign-in's values for that pair
    // (issuer, audience, keys address, service id: DEL-05), so it waits on them.
    { deliverable: centralOnSecondMac, blockedBy: ['central-foundation/DEL-02', 'central-foundation/DEL-03', 'central-foundation/DEL-18', 'DEL-05'] },
    { deliverable: bothPairsAccepted, blockedBy: ['DEL-01', 'DEL-02', 'DEL-06', 'DEL-04'] },
    { deliverable: stagingCloudflarePair, blockedBy: ['central-foundation/DEL-17', 'DEL-05', 'DEL-01'] },
    { deliverable: stagingTokioPair, blockedBy: ['central-foundation/DEL-17', 'DEL-05', 'DEL-02'] },
    { deliverable: signInValuesForCentral },
    // Agent-run checks need the Cloudflare sign-in deployed (DEL-06) and, for the
    // second-Mac pair's browser sign-in, the Turnstile-off option (DEL-09).
    { deliverable: stagingChecksThatAgentsRun, blockedBy: ['DEL-06', 'DEL-09'] },
    // The option is a sign-in code change proven on local hosts; it needs no deployed pair.
    { deliverable: stagingTurnstileOffOption },
    // The one-command pair runs the Node sign-in host that DEL-04 delivered,
    // so it waits on it.
    { deliverable: selfHostedPairOneCommand, blockedBy: ['DEL-04'] },
  ],
  { lead: 'mac-lead' },
);
