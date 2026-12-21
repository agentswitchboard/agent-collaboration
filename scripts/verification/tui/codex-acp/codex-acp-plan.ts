import { execFileSync } from 'node:child_process';
import { readFileSync, realpathSync } from 'node:fs';
import { isAbsolute } from 'node:path';

import { z } from 'zod';

import { declaredProviderSelectionSchema } from '../../../../verification/observations/mcp-control/observations/declared-model.ts';
import type { DeclaredProviderSelection } from '../../../../verification/observations/mcp-control/observations/declared-model.ts';
import { normalBuildManifestSchema } from '../../../../verification/observations/providers/acp/acp-metadata-models.ts';
import type { CompareRunRecord } from '../../../../verification/observations/providers/acp/codex-compare-evaluation.ts';
import {
	MAX_ROUTE_PREFIX_BYTES,
	MAX_ROUTE_SEGMENT_BYTES,
	requireClaudeRouteBinding,
} from '../../../../verification/observations/providers/claude/claude-route-window.ts';
import type { ClaudeRouteBinding } from '../../../../verification/observations/providers/claude/claude-route-window.ts';
import { artifactBindingSchema } from '../evidence/evidence-schema.ts';
import { sourceBinding, verifyArtifact } from '../evidence/source-binding.ts';
import { qualifyTerminal } from '../terminal/terminal-qualification.ts';
import {
	approvalJourney,
	approvalJourneySchema,
	scratchInsideOutput,
} from './codex-acp-approval-scenes.ts';
import { compareJourney, compareJourneySchema } from './codex-acp-compare-scenes.ts';
import { historicalRedSchema, runBuildSchema } from './codex-acp-historical-reds.ts';
import {
	codexInformationCommandSchema,
	informationJourney,
} from './codex-acp-information-scenes.ts';
import { cliMcpEndpoint } from './codex-acp-mcp-readback.ts';
import {
	codexSavedDefaultMessage,
	modelJourney,
	modelPickFields,
} from './codex-acp-model-scenes.ts';
import { requireApprovalScratchBinding } from './codex-acp-moved-run.ts';
import {
	refusedJourney,
	refusedJourneySchema,
	resumeJourney,
	resumeJourneySchema,
	tierJourney,
	tierJourneySchema,
} from './codex-acp-moved-scenes.ts';
import { codexOrdinaryPromptSchema, promptJourney } from './codex-acp-prompt-scenes.ts';
import { refreshJourney } from './codex-acp-refresh-scenes.ts';
import {
	CODEX_0_165_TEXT,
	codexFixtureTitleSchema,
	compactJourney,
	interruptJourney,
	pickerOnlyJourney,
	renameJourney,
	reopenJourney,
	skillJourney,
} from './codex-acp-scenes.ts';
import type { CodexJourney } from './codex-acp-scenes.ts';
import { codexAcpTargetSchema, qualifyCodexAcpTarget } from './codex-acp-target.ts';
import type { CodexAcpEndpoint } from './codex-acp-target.ts';
import { windowsJourneySchema, windowsJourneys } from './codex-acp-windows-scenes.ts';

const absolutePathSchema = z.string().refine(isAbsolute, 'absolute path required');
// The ACP providers every journey kind but `compare` runs against; `compare` also admits real Codex.
const providerSchema = z.enum(['claude', 'cursor']);

/** Every endpoint's journey provider; a new endpoint fails to compile until it is mapped here. */
const PROVIDER_FOR_ENDPOINT = {
	'claude-local': 'claude',
	'cursor-local': 'cursor',
	'codex-local': 'codex',
} as const satisfies Record<CodexAcpEndpoint, 'claude' | 'cursor' | 'codex'>;
export const codexAcpRunPlanSchema = z
	.strictObject({
		repository: absolutePathSchema,
		source_head: z.string().regex(/^[a-f0-9]{40}$/u),
		// The signed e2e libtest with the namespaced ACP PTY entry.
		driver: artifactBindingSchema,
		node: artifactBindingSchema,
		chrome: artifactBindingSchema,
		keys: z.enum(['legacy', 'kitty']),
		output: absolutePathSchema,
		target: codexAcpTargetSchema,
		// A Claude prompt or selected-skill route proof only: the declared normal debug Host's run
		// directory (its router-audit.jsonl and debug-host-context.json), the same Host process, the
		// byte bounds of the audit prefix hashed before Enter and of the segment read after it, and
		// the normal-build collaboration CLI whose managed-Session inventory reads isolate the window.
		claude_route: z
			.strictObject({
				host_run_directory: absolutePathSchema,
				host_pid: z.number().int().positive(),
				max_prefix_bytes: z.number().int().positive().max(MAX_ROUTE_PREFIX_BYTES),
				max_segment_bytes: z.number().int().positive().max(MAX_ROUTE_SEGMENT_BYTES),
				collaboration_cli: artifactBindingSchema,
			})
			.optional(),
		// The build this run drives. Only a baseline run may name the steps the catalog expects to
		// fail there (assignment Correction 21); every other step still runs and is recorded.
		build: runBuildSchema.default('head'),
		historical_reds: z.array(historicalRedSchema).default([]),
		journey: z.discriminatedUnion('kind', [
			z.strictObject({
				kind: z.literal('skill'),
				provider: providerSchema,
				skills: z.array(z.string().min(1)).min(1),
				prefix: z.string(),
				args: z.string().min(1),
				expected_effects: z.array(z.string().min(1)).min(1),
				image_path: absolutePathSchema.nullable(),
				effect_deadline_ms: z.number().int().positive().max(600_000),
			}),
			z.strictObject({
				kind: z.literal('compact'),
				provider: providerSchema,
				effect_deadline_ms: z.number().int().positive().max(600_000),
			}),
			z.strictObject({
				kind: z.literal('interrupt'),
				provider: providerSchema,
				prompt: z.string().min(1),
			}),
			// R1 without model input: the selected picker row, then the draft cleared.
			z.strictObject({
				kind: z.literal('picker'),
				provider: providerSchema,
				skill: z.string().min(1),
			}),
			// The reply this Session already holds, shown again on resume with no new prompt.
			z.strictObject({
				kind: z.literal('reopen'),
				provider: providerSchema,
				prior_reply: z.array(z.string().min(1)).min(1),
			}),
			// The refreshed catalogue page and stale bootstrap rows from the actual bound and unbound
			// model/list, the selected model row and optional effort row, the apply, and its text.
			z
				.strictObject({
					kind: z.literal('model'),
					provider: providerSchema,
					...modelPickFields,
				})
				.refine(
					(model) =>
						model.apply === 'session'
							? model.expected_outcome.length > 0 && model.saved_default === null
							: model.expected_outcome.length === 0 && model.saved_default !== null,
					'a session apply declares its outcome; a default apply declares only what it saves',
				),
			// Diagnostic rename probe, not a delivery gate: a harmless fixture title and the endpoint's
			// declared refusal text (first entry is the error cell's leading text; each fits one row).
			z.strictObject({
				kind: z.literal('rename'),
				provider: providerSchema,
				title: codexFixtureTitleSchema,
				expected_refusal: z.array(z.string().min(1)).min(1),
			}),
			// One built-in read-only inventory command with no arguments; its refusal text is Codex's own.
			z.strictObject({
				kind: z.literal('information'),
				provider: providerSchema,
				command: codexInformationCommandSchema,
			}),
			// One ordinary prompt and the completion line only its reply produces, within that bound.
			z.strictObject({
				kind: z.literal('prompt'),
				provider: providerSchema,
				selection: declaredProviderSelectionSchema,
				prompt: codexOrdinaryPromptSchema,
				completion: z.string().min(8),
				reply_deadline_ms: z.number().int().positive().max(600_000),
			}),
			// One ordinary prompt kept running through /skills, the manage view and Esc, the completion
			// line only its own reply produces, and the bound for that reply.
			z.strictObject({
				kind: z.literal('refresh'),
				provider: providerSchema,
				prompt: codexOrdinaryPromptSchema,
				completion: z.string().min(8),
				reply_deadline_ms: z.number().int().positive().max(600_000),
			}),
			// O5: one action script run identically against real Codex and a Router target.
			compareJourneySchema,
			// Built in D0, run live in D3 (resume, refused, tier) and D4 (approval).
			resumeJourneySchema,
			refusedJourneySchema,
			tierJourneySchema,
			approvalJourneySchema,
			// Two concurrent windows on one thread (D3).
			windowsJourneySchema,
		]),
	})
	.refine(
		(plan) =>
			plan.claude_route === undefined ||
			((plan.journey.kind === 'prompt' || plan.journey.kind === 'skill') &&
				plan.journey.provider === 'claude' &&
				plan.target.endpoint_id === 'claude-local'),
		'a Claude route proof is admitted only for a Claude prompt or selected-skill plan',
	)
	.refine(
		(plan) =>
			plan.target.wire_tee === null || plan.target.wire_tee.recording.startsWith(`${plan.output}/`),
		'the wire tee recording belongs under the run output',
	)
	.refine(
		(plan) =>
			plan.journey.kind !== 'compare' ||
			(plan.target.wire_tee !== null && plan.target.status_line.length >= 2),
		'a comparison run records the wire and shows the model and context window in its footer',
	)
	.refine(
		(plan) =>
			plan.journey.kind !== 'compare' ||
			(plan.journey.initial_selection === null) === (plan.journey.provider === 'codex'),
		'a Router comparison target declares its initial selection; the real-Codex reference does not',
	)
	.refine(
		(plan) =>
			(plan.journey.kind !== 'resume' &&
				plan.journey.kind !== 'tier' &&
				plan.journey.kind !== 'approval' &&
				plan.journey.kind !== 'windows') ||
			plan.target.wire_tee !== null,
		'a resume, tier, approval or two-window run records the wire',
	)
	.refine(
		(plan) =>
			plan.journey.kind !== 'resume' ||
			plan.target.native_thread_id === null ||
			plan.journey.expected_thread_id !== plan.target.native_thread_id,
		'a resume run picks another thread than the one the CLI launched on',
	)
	.refine(
		(plan) =>
			plan.journey.kind !== 'approval' ||
			plan.target.endpoint_id === 'claude-local' ||
			plan.target.endpoint_id === 'codex-local',
		'an approval run needs a Claude Router Session or the real-Codex reference; Cursor has none',
	)
	.refine(
		(plan) =>
			plan.journey.kind !== 'approval' ||
			scratchInsideOutput(plan.journey.scratch_directory, plan.output),
		'the approval scratch directory lies inside the run output',
	)
	.refine(
		(plan) => plan.target.reference_model === null || plan.target.wire_tee !== null,
		'the real-Codex reference records the wire: its model is proved from its own thread/start',
	)
	.refine(
		(plan) =>
			plan.historical_reds.length === 0 ||
			(plan.build === 'baseline' && plan.journey.kind === 'compare'),
		'only a baseline comparison run may name historical reds; a head run stays strict',
	)
	.readonly();
export type CodexAcpRunPlan = z.infer<typeof codexAcpRunPlanSchema>;

/** A comparison run against a Router target reads the provider's own Usage items back. */
export function compareReadsProviderUsage(plan: CodexAcpRunPlan): boolean {
	return plan.journey.kind === 'compare' && plan.journey.provider !== 'codex';
}

/** The declared selection a Router comparison target must still hold before its first Enter. */
export function compareInitialSelection(plan: CodexAcpRunPlan): DeclaredProviderSelection {
	if (plan.journey.kind !== 'compare' || plan.journey.initial_selection === null)
		throw new Error('a Router comparison target needs its initial selection');
	return plan.journey.initial_selection;
}

/** The bound for the usage readback: every reply deadline of the script plus a fixed margin. */
export function journeyDeadlineMs(plan: CodexAcpRunPlan): number {
	if (plan.journey.kind !== 'compare') return 60_000;
	return plan.journey.reply_deadline_ms * 2 + plan.journey.model.outcome_deadline_ms + 120_000;
}

/** What the evaluation needs to know about this run, written next to its tee recording. */
export function compareRunRecord(plan: CodexAcpRunPlan): CompareRunRecord {
	const { journey, target } = plan;
	if (journey.kind !== 'compare' || target.wire_tee === null)
		throw new Error('a comparison run record needs a compare journey and a wire tee');
	return {
		run_kind: journey.provider === 'codex' ? 'codex-reference' : 'router-candidate',
		wire_recording: target.wire_tee.recording,
		scripted_settings: journey.scripted_settings,
		// Approvals are not driven by this journey; none are observed.
		agent_approval_outcomes: null,
	};
}

/** The composed-input checkpoint a route proof's baseline follows, or none without a proof. */
export function routeBaselineScene(
	plan: CodexAcpRunPlan,
): 'prompt-composed' | 'skill-input-composed' | null {
	if (plan.claude_route === undefined) return null;
	return plan.journey.kind === 'skill' ? 'skill-input-composed' : 'prompt-composed';
}

export function claudeRouteBinding(plan: CodexAcpRunPlan): ClaudeRouteBinding | null {
	const route = plan.claude_route;
	if (route === undefined) return null;
	return {
		hostRunDirectory: route.host_run_directory,
		hostPid: route.host_pid,
		serviceDirectory: plan.target.service_directory,
		serviceId: plan.target.expected_service_id,
		serviceEpoch: plan.target.expected_service_epoch,
		collaborationCli: route.collaboration_cli,
		maxPrefixBytes: route.max_prefix_bytes,
		maxSegmentBytes: route.max_segment_bytes,
	};
}

export function codexJourneyFor(plan: CodexAcpRunPlan): CodexJourney {
	const journey = plan.journey;
	if (journey.provider !== PROVIDER_FOR_ENDPOINT[plan.target.endpoint_id])
		throw new Error('journey provider differs from the target endpoint');
	if (journey.kind === 'compare') return compareJourney(journey);
	if (journey.kind === 'windows') return windowsJourneys(journey).windowA;
	if (journey.kind === 'resume') return resumeJourney(journey);
	if (journey.kind === 'refused') return refusedJourney(journey);
	if (journey.kind === 'tier') return tierJourney(journey);
	if (journey.kind === 'approval') return approvalJourney(journey);
	if (journey.kind === 'skill')
		return skillJourney({
			provider: journey.provider,
			skills: journey.skills,
			prefix: journey.prefix,
			args: journey.args,
			expectedEffects: journey.expected_effects,
			imagePath: journey.image_path,
			effectDeadlineMs: journey.effect_deadline_ms,
		});
	if (journey.kind === 'compact')
		return compactJourney(journey.provider, journey.effect_deadline_ms);
	if (journey.kind === 'interrupt') return interruptJourney(journey.provider, journey.prompt);
	if (journey.kind === 'picker') return pickerOnlyJourney(journey.provider, journey.skill);
	if (journey.kind === 'reopen') return reopenJourney(journey.provider, journey.prior_reply);
	if (journey.kind === 'rename')
		return renameJourney(journey.provider, journey.title, journey.expected_refusal);
	if (journey.kind === 'information') return informationJourney(journey.provider, journey.command);
	if (journey.kind === 'prompt')
		return promptJourney({
			provider: journey.provider,
			prompt: journey.prompt,
			completion: journey.completion,
			replyDeadlineMs: journey.reply_deadline_ms,
		});
	if (journey.kind === 'refresh')
		return refreshJourney({
			provider: journey.provider,
			prompt: journey.prompt,
			completion: journey.completion,
			replyDeadlineMs: journey.reply_deadline_ms,
		});
	// The success cell must fit one grid row at this viewport, or its whole line cannot be read.
	if (
		journey.saved_default !== null &&
		`${CODEX_0_165_TEXT.infoPrefix}${codexSavedDefaultMessage(journey.saved_default)}`.length >
			plan.target.viewport.columns
	)
		throw new Error('the saved-default success cell would wrap at this viewport');
	return modelJourney({
		provider: journey.provider,
		cataloguePage: journey.catalogue_page,
		staleRows: journey.stale_rows,
		modelNavigation: journey.model_navigation,
		target: {
			displayName: journey.target.display_name,
			number: journey.target.number,
			isCurrent: journey.target.is_current,
		},
		effort:
			journey.effort === null
				? null
				: {
						navigation: journey.effort.navigation,
						value: journey.effort.value,
						number: journey.effort.number,
						isDefault: journey.effort.is_default,
						isCurrent: journey.effort.is_current,
					},
		apply: journey.apply,
		expectedOutcome: journey.expected_outcome,
		savedDefault: journey.saved_default,
		outcomeDeadlineMs: journey.outcome_deadline_ms,
	});
}

/** Everything a run needs, checked without launching Codex. */
export async function checkCodexAcp(plan: CodexAcpRunPlan): Promise<CodexJourney> {
	if (sourceBinding(plan.repository).head !== plan.source_head)
		throw new Error('declared source head changed');
	for (const artifact of [plan.driver, plan.node, plan.chrome]) verifyArtifact(artifact);
	execFileSync('/usr/bin/codesign', ['--verify', '--strict', plan.driver.path]);
	const listing = execFileSync(
		plan.driver.path,
		['quota_storyboard::compiled_codex_acp_grid_observation', '--exact', '--list', '--ignored'],
		{ encoding: 'utf8' },
	);
	if (!listing.split('\n').includes('quota_storyboard::compiled_codex_acp_grid_observation: test'))
		throw new Error('declared Codex ACP test entry absent');
	if (realpathSync(process.execPath) !== plan.node.path || process.version !== 'v26.13.0')
		throw new Error('the run must use the declared Node v26.13.0');
	await qualifyTerminal();
	qualifyCodexAcpTarget(plan.target);
	if (plan.journey.kind === 'prompt' || compareReadsProviderUsage(plan))
		cliMcpEndpoint(plan.target);
	requireApprovalScratchBinding(plan);
	const binding = claudeRouteBinding(plan);
	if (binding !== null) {
		const observerPlan = plan.target.observer_plan;
		if (observerPlan === null) throw new Error('a route proof needs the target observer plan');
		requireClaudeRouteBinding(binding);
		verifyArtifact(binding.collaborationCli);
		const observer = z
			.looseObject({
				host_pid: z.number().int(),
				build_manifest: absolutePathSchema,
				collaboration_cli: z.string(),
			})
			.parse(JSON.parse(readFileSync(observerPlan, 'utf8')));
		if (observer.host_pid !== binding.hostPid)
			throw new Error('the route proof names another Host than its observer plan');
		// The inventory reads use the normal build's own collaboration CLI, the one its observer runs.
		const built = normalBuildManifestSchema.parse(
			JSON.parse(readFileSync(observer.build_manifest, 'utf8')),
		).binaries['agent-collaboration'];
		if (
			observer.collaboration_cli !== binding.collaborationCli.path ||
			built?.path !== binding.collaborationCli.path ||
			built.sha256 !== binding.collaborationCli.sha256
		)
			throw new Error('the route proof binds another collaboration CLI than the normal build');
	}
	return codexJourneyFor(plan);
}
