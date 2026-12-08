import { defineDelivery } from './design-sdk.generated.ts';
import design from './design.ts';

export default defineDelivery(
	design,
	[],
	{ lead: 'sign-in-lead' },
);
