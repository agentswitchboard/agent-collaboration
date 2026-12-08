import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';

export default defineDelivery(
  design,
  [],
  { lead: 'mac-lead' },
);
