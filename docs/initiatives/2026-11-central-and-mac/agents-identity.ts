import { agentId } from './projects/2026-11-messages/design-sdk.generated.ts';

const centralLead = agentId('e69c260f-028a-45be-8d9b-f7e1a5d3570b');
const macLead = agentId('2352c15e-ca31-4a9c-9d6c-c32d768c9b1b');
const signInLead = agentId('cd5902e2-2105-4472-adde-031ae6496e30');
const schemaLead = agentId('01a1edc4-00d4-70b3-99e3-ed5ab2304333');
const initiativeLead = agentId('b106a39a-133a-4627-8219-29af98041dcc');
const m3M4Lead = agentId('d4d5c3ad-b762-4065-b3ad-9f820e4c696d');
const m3DesignLead = agentId('b6c5a046-59b2-465e-b566-f57f0f06cf98');

const decemberInitiativeLead = agentId('f5afce79-a3af-4a2e-98ee-fdcc508b2c07');

export default {
  owner: 'owner',
  agents: {
    'central-lead': centralLead,
    'mac-lead': macLead,
    'sign-in-lead': signInLead,
    'schema-lead': schemaLead,
    'initiative-lead': initiativeLead,
    'initiative-lead-2026-12': decemberInitiativeLead,
    'm3-m4-lead': m3M4Lead,
    'm3-design-lead': m3DesignLead,
  },
};
