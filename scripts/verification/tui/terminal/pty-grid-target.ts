import type { ArtifactBinding } from '../evidence/evidence-schema.ts';
import type { ComponentScenario } from '../fixtures/component-fixture-contract.ts';

export type KeyProtocol = 'legacy' | 'kitty';
export interface PtyGridTarget {
	readonly node?: ArtifactBinding;
	readonly product?: ArtifactBinding;
	readonly repository: string;
	readonly driver: string;
	readonly surface:
		| 'sessions'
		| 'sessions-filters'
		| 'quota'
		| 'quota-filters'
		| 'normal'
		| 'hard'
		| 'public-sessions'
		| 'showcase'
		| 'quota-effects'
		| 'codex-acp';
	readonly keys: KeyProtocol;
	readonly evidence: string;
	readonly componentBinary?: string;
	readonly componentDispatchReceipt?: string;
	readonly componentScenario?: ComponentScenario;
	readonly componentReleaseFile?: string;
	readonly sessionsReceiptDirectory?: string;
	readonly sessionsPreferencesDirectory?: string;
	readonly publicEnvironment?: NodeJS.ProcessEnv;
	readonly showcaseEnvironment?: NodeJS.ProcessEnv;
	readonly quotaEffectEnvironment?: NodeJS.ProcessEnv;
	readonly handshakeOnly?: boolean;
	readonly storyboardVariant?:
		| 'wide-glyph-left-border'
		| 'source-qualified-outcome'
		| 'configured-source-new'
		| 'stopped-native-claude'
		| 'local-codex-new'
		| 'new-machine-uncommitted'
		| 'source-options-add'
		| 'source-options-remove'
		| 'source-options-replace'
		| 'fork-ssh-profile'
		| 'claude-new-success'
		| 'large-list'
		| 'r19-grouping';
}
export function ptyGridDriverEntry(surface: PtyGridTarget['surface']): string {
	switch (surface) {
		case 'codex-acp':
			return 'quota_storyboard::compiled_codex_acp_grid_observation';
		case 'quota':
		case 'quota-filters':
		case 'quota-effects':
		case 'normal':
		case 'hard':
			return 'quota_storyboard::compiled_grid_terminal_observation';
		case 'public-sessions':
			return 'quota_storyboard::compiled_public_sessions_grid_observation';
		case 'sessions':
		case 'sessions-filters':
		case 'showcase':
			return 'quota_storyboard::compiled_grid_terminal_observation';
	}
	const exhaustive: never = surface;
	throw new Error('unknown driver surface: ' + String(exhaustive));
}
export function ptyGridDriverArguments(surface: PtyGridTarget['surface']): readonly string[] {
	return [ptyGridDriverEntry(surface), '--exact', '--ignored', '--nocapture', '--test-threads=1'];
}
