// Generated from the published schemas of session-read-contract-v1-r11. Do not edit.
// Regenerate with UPDATE_SESSION_READ_CONTRACT=1 and the switchboard-session-payloads tests.
// Patterns, lengths and numeric ranges are schema rules a type cannot carry.

export type AccountStateChangedPayload = { currentLabel?: (string | null); currentProfileId?: (string | null); switchState: SessionAccountSwitchState; terminalOutcome?: (SessionAccountSwitchOutcome | null) };

export type AccountSwitchPhase = ("pendingAtTurnEnd" | "rebindingAffinity" | "quiescingSource" | "preflightCollisionCheck" | "backingUp" | "moving" | "pinUpdating" | "openingTarget" | "quiescingTargetForRollback" | "rollingBack" | "rollbackPending");

export type AccountSwitchRefusalCode = ("alreadyOnProfile" | "profileNotEligible" | "profileNotFound" | "switchAlreadyInProgress" | "requestIdConflict" | "turnStalledUseCancelAndContinue" | "supersededByNewSwitch" | "interruptedByRestart" | "targetCollision" | "unknownChatArtifact" | "unsupportedMediaCasFiles" | "unsafeProfilePath" | "backupFailed" | "databaseCorrupt" | "affinityRebindFailed" | "pinConflict" | "rollbackPending" | "singleAccountHarnessUntilProxyV2" | "targetRequiredUntilProxyV2" | "unsupportedHarness" | "permissionDenied");

export type AccountSwitchTiming = ("atTurnEnd" | "cancelActiveTurnAndContinue");

export type AccountSwitchWarning = ({ floorBasisPoints: number; kind: "belowWeeklyFloor"; remainingBasisPoints?: (number | null) } | { kind: "quotaExhausted"; resetAtMs?: (number | null) } | { kind: "accountInCooldown"; untilMs?: (number | null) } | { kind: "quotaReadingStale" });

export type ActionAvailability = ({ yes: Confirmed } | { no: ActionReason });

export type ActionReason = ("notOpen" | "notLoaded" | "agentCannot" | "notDriver" | "notOwner" | "noCatalogue" | "routerNotConnected");

export type AgentCommand = { description: string; inputHint?: (string | null); name: string };

export type AgentEndpoint = { endpointId: string; serviceId: string };

export type AgentLoadState = ("loaded" | "notLoaded");

export type AgentMode = { id: string; name: string; requiresFullAccessApproval?: boolean };

export type AgentModel = { efforts: Array<string>; id: string; name: string };

export type AgentProgram = ("claude" | "cursor" | "antigravity" | "codex");

export type AgentSkill = { description: string; name: string };

/**
 * One approval request raised by a Router.
 */
export type ApprovalRequestId = string;

export type AssistantBody = ({ kind: "message"; text: BoundedText } | { kind: "thinking"; text: BoundedText } | { call: ToolCall; kind: "toolCall" } | { entries: Array<PlanEntry>; kind: "plan" } | { kind: "other"; sourceKind: string; text?: (string | null) });

export type AttachmentGeneration = number;

export type AttachmentId = string;

export type AttachmentLimits = { maxBytes: number; maxCount: number; measured: boolean; mediaTypes: Array<string> };

/**
 * The approval authority's own list of what is waiting now, kept apart from the log.
 */
export type AuthorityWaitingList = { kind: "unavailable" };

/**
 * How an authorized, session-targeted read ended. Each carries the full read address.
 */
export type AuthorizedSessionEnding = ({ address: SessionReadAddress; kind: "success" } | { address: SessionReadAddress; kind: "startAgain"; reason: StartAgainReason } | { address: SessionReadAddress; kind: "unavailable"; reason: UnavailableReason } | { address: SessionReadAddress; kind: "cancelledOrTimedOut" });

/**
 * The manifest a stage begins with: everything the receipt will name (R60).
 */
export type BeginStageRequest = { address: SessionReadAddress; attachments?: Array<AttachmentId>; displayAlias?: (string | null); encodedLen: number; expiresAtMs: number; isText: boolean; mediaType: string; name: string; readVersion: ReadContractVersion; requestId: RequestId; senderSequence?: (number | null); settings: PromptSettings; sha256Hex: Sha256Hex; verb: StagedVerb };

/**
 * The Router's UUIDv7 for one body kept by reference in the log's file store (R78).
 */
export type BodyBlobId = string;

/**
 * Text as reported, or its kept part with the full UTF-8 size when the producer cut it.
 */
export type BoundedText = ({ cut: true; fullBytes: DecimalCount; text: string } | { cut: false; text: string });

export type CapabilitiesRequest = { address: SessionReadAddress; readVersion: ReadContractVersion };

export type CapabilitiesResponse = (SessionCapabilities | ClientEnding);

export type Catalogue = ("lastSeen" | "none");

/**
 * The never-reused Central identity of one provider session incarnation.
 */
export type CentralSessionId = string;

export type ClientEnding = ({ kind: "refused" } | { kind: "unavailable"; reason: UnavailableReason });

export type ClientSetting = ("model" | "effort" | "mode");

/**
 * What the command asks the session to do.
 */
export type CommandAction = ({ kind: "compactSession" } | { kind: "closeSession" } | { kind: "reopenSession" } | { kind: "archiveSession" } | { kind: "autoPrompt"; parts: Array<PromptPart>; settings: PromptSettings } | { expectedIdleState: ExpectedIdleState; kind: "explicitStart"; parts: Array<PromptPart>; settings: PromptSettings } | { kind: "explicitSteer"; parts: Array<PromptPart>; targetTurnId: TurnId } | { kind: "queuePrompt"; parts: Array<PromptPart>; settings: PromptSettings } | { expectedVersion: number; kind: "sendQueuedNow"; targetRequestId: RequestId } | { expectedVersion: number; kind: "deleteQueued"; targetRequestId: RequestId } | { expectedVersion: number; kind: "pullBackQueued"; targetRequestId: RequestId } | { kind: "resumeQueue" } | { kind: "interruptTurn"; targetTurnId: TurnId } | { kind: "renameSession"; title: string } | { cutItemId?: (ItemId | null); kind: "forkSession" } | { kind: "rewindSession" });

/**
 * How a command was decided.
 */
export type CommandEnding = ({ eventNumber: number; kind: "compactionStarted"; turnId: TurnId } | { eventNumber: number; kind: "closed" } | { eventNumber: number; kind: "reopened" } | { eventNumber: number; kind: "archived" } | { eventNumber: number; kind: "received" } | { eventNumber: number; kind: "queued"; order: number; version: number } | { eventNumber: number; itemId: ItemId; kind: "started"; turnId: TurnId } | { eventNumber: number; itemId: ItemId; kind: "steered"; turnId: TurnId } | { eventNumber: number; kind: "mayHaveHappened" } | { eventNumber: number; kind: "stopRequested"; turnId: TurnId } | { kind: "stopRequestedRecordingUnavailable"; turnId: TurnId } | { change: QueueChange; eventNumber: number; kind: "queueChanged" } | { kind: "beingDelivered"; targetRequestId: RequestId } | { kind: "alreadyPlaced"; targetRequestId: RequestId } | { eventNumber: number; kind: "renamed"; title: string } | { child: ForkedSession; eventNumber: number; kind: "forked" } | { eventNumber?: (number | null); expectedSequence?: (number | null); kind: "refused"; next: CommandNextMove; reason: CommandRefusalCode });

/**
 * What the sender can do next after a refusal (R64, R65, R73).
 */
export type CommandNextMove = ("refreshAndResend" | "steerOrQueue" | "sendNewPrompt" | "queuePrompt" | "askAgainLater" | "sendInPieces" | "newRequestId" | "sendMissingFirst" | "nothing");

/**
 * Where a command stands, as its newest receipt event says (R62).
 */
export type CommandReceiptState = ("received" | "queued" | "paused" | "resumed" | "claimed" | "placed" | "seenAtAgent" | "ended" | "failedBeforeEffect" | "refused" | "cancelled" | "pulledBack" | "expired" | "retired");

/**
 * What a reader who may drive the session is told of one receipt event (R71): its
 * state, the turn it named and, for a refusal, why. Never the prompt itself.
 */
export type CommandReceiptStatus = { refusal?: (CommandRefusalCode | null); state: CommandReceiptState; turnId?: (TurnId | null); waitingReason?: (WaitingReason | null) };

/**
 * Why the Router refused a command it recorded, or would refuse it. A refusal for a
 * caller who may not drive or may not see the session is never one of these: it is the
 * one generic refusal and nothing is written (R70, D43).
 */
export type CommandRefusalCode = (("sessionClosed" | "sessionArchived" | "compactUnsupported" | "sessionEnded") | "requestIdConflict" | "requestRetired" | "requestExpired" | "outOfOrder" | "stateExpired" | "sessionStateChanged" | "turnRunning" | "noRunningTurn" | "turnEnded" | "steerUnsupported" | "queueFull" | "versionMismatch" | "turnAlreadyEnded" | "recordingBehind" | "stopNotSettled" | "permissionWithdrawn" | "forkUnsupported" | "forkUnavailable" | "forkRefused" | "rewindUnsupported" | "emptyTitle" | "agentRenameUnsupported" | "contentUnsupported" | "promptTooLarge" | "stageRetired" | "stageMismatch" | "historyNotRestored" | "bodyHashMismatch" | "unknownEntry");

/**
 * One command for one session, from one sender, under one request id.
 */
export type CommandRequest = { action: CommandAction; address: SessionReadAddress; displayAlias?: (string | null); expiresAtMs: number; readVersion: ReadContractVersion; requestId: RequestId; senderSequence?: (number | null); sideLeaseId?: (SideLeaseId | null) };

/**
 * The reply to a command.
 */
export type CommandResponse = ({ attachmentId: AttachmentId; bytes: number; expiresAtMs: number; kind: "attachmentStored" } | { address: SessionReadAddress; ending: CommandEnding; kind: "answered"; requestId: RequestId } | { kind: "refused" } | { kind: "unavailable"; reason: UnavailableReason });

export type Confirmed = true;

/**
 * A nonnegative integer represented on the wire by its exact decimal digits.
 */
export type DecimalCount = string;

/**
 * The idle state the sender saw, which an explicit start names (R64, A21).
 */
export type ExpectedIdleState = { historyId: HistoryId; issuedAtMs: number; lastEventNumber: number; lastTurnId?: (TurnId | null) };

export type FileChange = { change: FileChangeKind; diff?: (FileDiff | null); path: BoundedText };

export type FileChangeKind = ({ kind: "added" } | { kind: "changed" } | { kind: "removed" } | { from: string; kind: "moved" });

export type FileDiff = ({ kind: "texts"; new: string; old?: (string | null) } | { kind: "unifiedPatch"; patch: string } | { bytes: DecimalCount; kind: "cut" });

export type FileEntry = { kind: FileKind; path: string };

export type FileFilter = ("file" | "directory" | "any");

export type FileKind = ("file" | "directory");

export type FileLimit = number;

export type FileLocation = { line?: (number | null); path: BoundedText };

export type FileRefusal = "folderMissing";

export type FileResults = ({ entries: Array<FileEntry>; stoppedBy?: (FileStop | null); truncated: boolean } | { refused: FileRefusal });

export type FileStop = ("entries" | "time");

export type FilesFindRequest = { address: SessionReadAddress; kind: FileFilter; limit: FileLimit; query: string; readVersion: ReadContractVersion };

export type FilesFindResponse = (FileResults | ClientEnding);

export type FirstSeenAtMs = number;

/**
 * How a follow stream ended. `Refused` carries nothing about the session.
 */
export type FollowEnd = ({ kind: "refused" } | { ending: AuthorizedSessionEnding; kind: "ended"; lastPosition?: (SessionPosition | null) });

/**
 * One frame of a follow stream. Frames are numbered from 1 within one follow call.
 */
export type FollowFrame = ({ kind: "event"; ordinal: FrameOrdinal; position: SessionPosition; record: SessionEventRecord } | { asOf: IssuedPosition; historyId: HistoryId; items: Array<Item>; kind: "baseline"; openTurnId?: (TurnId | null); ordinal: FrameOrdinal } | { itemId: ItemId; kind: "openText"; ordinal: FrameOrdinal; partId: PartId; partRevision: number; text: BoundedText } | { fromByte: number; itemId: ItemId; kind: "textAddition"; ordinal: FrameOrdinal; partId: PartId; partRevision: number; text: string } | { kind: "waitingListChanged"; ordinal: FrameOrdinal } | { end: FollowEnd; kind: "end"; ordinal: FrameOrdinal });

/**
 * The caller's request to follow one session.
 */
export type FollowRequest = { address: SessionReadAddress; maxBytes: number; readVersion: ReadContractVersion; sideLeaseId?: (SideLeaseId | null); start: FollowStart };

/**
 * Where a follow begins.
 */
export type FollowStart = ({ asOf: IssuedPosition; historyId: HistoryId; kind: "afterPage" } | { kind: "afterPosition"; position: SessionPosition } | { asOf?: (IssuedPosition | null); kind: "baselineAsOf" });

/**
 * The session a fork made: Router-made ids, the same workspace and Mac (R76, D44).
 */
export type ForkedSession = { centralSessionId: CentralSessionId; historyId: HistoryId; sessionId: SessionId };

/**
 * The positive frame number assigned by the Router within one watch call.
 */
export type FrameOrdinal = number;

/**
 * The name of an assistant group within a session.
 */
export type GroupId = string;

/**
 * The assistant group and its fixed place in session history.
 */
export type GroupPlace = { id: GroupId; order: ItemOrder };

/**
 * One Router-minted saved history of a session; a destructive replacement makes a new one.
 */
export type HistoryId = string;

/**
 * For a page around a search hit: whether the hit's item changed since the search.
 */
export type HitMatch = ("unchanged" | "changed");

/**
 * What inspect found. The saved head is the last committed event when inspect read it;
 * it is not a promise that the head is still the latest.
 */
export type InspectBody = { readiness: SessionReadiness };

/**
 * The caller's request to inspect one session.
 */
export type InspectRequest = { address: SessionReadAddress; readVersion: ReadContractVersion; sideLeaseId?: (SideLeaseId | null) };

/**
 * The reply to a session-targeted read call carrying the body type `Body`.
 */
export type InspectResponse = ({ address: SessionReadAddress; body: InspectBody; kind: "ok"; unreadableWaiting?: (number | null); waitingPrompts: Array<WaitingPromptSummary> } | { address: SessionReadAddress; error: SessionTargetError; kind: "targetError" } | { ending: SessionReadEnding; kind: "ending" } | { ending: MachineReadEnding; kind: "preTargetEnding" });

/**
 * The issuing Router's exact position within the history of a session.
 */
export type IssuedPosition = string;

/**
 * The latest body of an item at its fixed place in session history.
 */
export type Item = { body: ItemBody; firstSeenAtMs: FirstSeenAtMs; id: ItemId; order: ItemOrder; turn?: (TurnId | null) };

/**
 * The role an item is drawn under determines the bodies it can carry.
 */
export type ItemBody = ({ body: UserBody; kind: "user" } | { body: AssistantBody; group: GroupPlace; kind: "assistant" } | { body: SessionBody; kind: "session" });

/**
 * A stable name for an item within a session.
 */
export type ItemId = string;

/**
 * An item's or group's fixed place, written as exact decimal text.
 */
export type ItemOrder = DecimalCount;

/**
 * Where the full body of a large user message is kept (R78): its blob, type, name, size,
 * hash and its order among the message's parts. A reader verifies the whole body against
 * the hash before using it (R79).
 */
export type LargeBodyRef = { blobId: BodyBlobId; fullBytes: DecimalCount; mediaType: string; name: string; partOrder: number; sha256Hex: Sha256Hex };

/**
 * A nonempty range starting at a one-based line number.
 */
export type LineRange = { firstLine: number; lineCount: number };

/**
 * The answer body for a load request or load query: the caller's operation and its state.
 * A load that cannot run ends with a read ending instead of a body.
 */
export type LoadBody = { operationId: SessionOperationId; state: LoadState };

/**
 * The caller's read-only query for a load identified by its address and operation ID.
 */
export type LoadQuery = { address: SessionReadAddress; operationId: SessionOperationId; sideLeaseId?: (SideLeaseId | null) };

/**
 * The caller's request to start a session load under an operation ID it already holds.
 */
export type LoadRequest = { address: SessionReadAddress; operationId: SessionOperationId; sideLeaseId?: (SideLeaseId | null) };

/**
 * The reply to a session-targeted read call carrying the body type `Body`.
 */
export type LoadResponse = ({ address: SessionReadAddress; body: LoadBody; kind: "ok"; unreadableWaiting?: (number | null); waitingPrompts: Array<WaitingPromptSummary> } | { address: SessionReadAddress; error: SessionTargetError; kind: "targetError" } | { ending: SessionReadEnding; kind: "ending" } | { ending: MachineReadEnding; kind: "preTargetEnding" });

/**
 * Where one admitted load stands: `loading` while the agent program starts, then `loaded`
 * once the session can be followed live.
 */
export type LoadState = ("loading" | "loaded");

/**
 * The Router install's durable identity, shared with central.
 */
export type MachineId = string;

/**
 * How a machine-wide or not-yet-targeted read ended. It never names a session.
 */
export type MachineReadEnding = ({ kind: "success" } | { kind: "refused" } | { kind: "unavailable"; machineId: MachineId; reason: UnavailableReason } | { kind: "cancelledOrTimedOut"; machineId: MachineId });

/**
 * A reported nonnegative decimal amount with its original fractional precision.
 */
export type MoneyAmount = string;

/**
 * The currency name supplied with a money amount.
 */
export type MoneyCurrency = string;

/**
 * One approval wait the session's log had open at the pinned event.
 */
export type ObservedWait = { openedAt: IssuedPosition; request: ObservedWaitRequest; turn?: (TurnId | null) };

/**
 * Which approval a wait was for, as far as this caller may see.
 */
export type ObservedWaitRequest = ({ kind: "redacted" } | { approvalRequestId: ApprovalRequestId; kind: "visible" });

/**
 * One page. Every item is its latest saved body at or before `as_of`; text still being
 * written is never merged in. The reader refuses a page that breaks [`PageBodyError`]'s rules.
 */
export type PageBody = { asOf: IssuedPosition; historyId: HistoryId; hit?: (HitMatch | null); items: Array<Item>; newer: PageEdge; older: PageEdge; openTurnId?: (TurnId | null); pinId: PinId };

/**
 * What lies past one edge of a page, under the same pin.
 */
export type PageEdge = ({ kind: "exhausted" } | { from: ItemOrder; kind: "more" });

/**
 * The caller's request for one page.
 */
export type PageRequest = { address: SessionReadAddress; limit: number; maxBytes: number; readVersion: ReadContractVersion; selector: PageSelector; sideLeaseId?: (SideLeaseId | null) };

/**
 * The reply to a session-targeted read call carrying the body type `Body`.
 */
export type PageResponse = ({ address: SessionReadAddress; body: PageBody; kind: "ok"; unreadableWaiting?: (number | null); waitingPrompts: Array<WaitingPromptSummary> } | { address: SessionReadAddress; error: SessionTargetError; kind: "targetError" } | { ending: SessionReadEnding; kind: "ending" } | { ending: MachineReadEnding; kind: "preTargetEnding" });

/**
 * Which slice to read. `Newest` and `Around` take a fresh pin; the others continue one.
 */
export type PageSelector = ({ kind: "newest" } | { before: ItemOrder; kind: "olderThan"; pinId: PinId } | { after: ItemOrder; kind: "newerThan"; pinId: PinId } | { kind: "around"; target: SearchHitRef });

/**
 * The name of one open text part of an item whose text is still arriving.
 */
export type PartId = string;

/**
 * One Router-issued page pin: a short-lived lease on a session history cut at one event.
 */
export type PinId = string;

export type PlanEntry = { priority?: (PlanEntryPriority | null); state: PlanEntryState; text: string };

export type PlanEntryPriority = ("high" | "medium" | "low");

export type PlanEntryState = ("pending" | "inProgress" | "completed");

/**
 * One part of a prompt, in order.
 */
export type PromptPart = ({ attachmentId: AttachmentId; kind: "attachment" } | { kind: "text"; text: string });

/**
 * The settings chosen for a prompt, where the request named them (R80).
 */
export type PromptSettings = { mode?: (string | null); model?: (string | null) };

/**
 * One part of a pulled-back prompt, in order, as it was admitted (R67, R78).
 */
export type PulledBackPart = ({ attachmentId: AttachmentId; bytes: number; kind: "attachment"; mediaType: string; name: string } | { kind: "text"; text: string } | { bodyRef: LargeBodyRef; kind: "byReference"; preview: string });

/**
 * What a queue change did.
 */
export type QueueChange = ({ kind: "deleted" } | { kind: "pulledBack"; parts: Array<PulledBackPart> } | { kind: "released" } | { kind: "resumed" });

export type RawInput = ({ kind: "notReported" } | { kind: "value"; value: unknown } | { bytes: DecimalCount; kind: "tooLarge" });

export type ReadContractVersion = number;

/**
 * One idempotent caller-supplied request or operation identifier.
 */
export type RequestId = string;

/**
 * One Router process run registered with central.
 */
export type RouterRunId = string;

/**
 * One page of a search result set.
 */
export type SearchBody = { hits: Array<SearchHit>; next: SearchNext; resultId: SearchResultId; truncated: boolean };

/**
 * One hit: where it is, its revision (in `hit`), the field that matched and, when the
 * caller may see it, a bounded snippet.
 */
export type SearchHit = { address: SessionReadAddress; hit: SearchHitRef; matchedField: SearchMatchedField; snippet?: (BoundedText | null) };

/**
 * One item a search returned: its history, stable id, fixed place, and the saved event
 * whose body matched. Choosing the hit sends this whole reference, so the page around it
 * can say whether the item changed since that revision.
 */
export type SearchHitRef = { historyId: HistoryId; itemId: ItemId; place: ItemOrder; revision: IssuedPosition };

/**
 * Which searched field of the item matched (session-stream R55, D31). A tool's output is
 * never searched.
 */
export type SearchMatchedField = ("userMessage" | "assistantText" | "toolRequest");

/**
 * Whether the result set has more hits.
 */
export type SearchNext = ({ kind: "exhausted" } | { fromHit: number; kind: "more" });

export type SearchOver = ("fileNames" | "fileContents" | "web");

/**
 * The caller's search over the sessions it may read on one machine.
 */
export type SearchRequest = { limit: number; machineId: MachineId; readVersion: ReadContractVersion; selector: SearchSelector; sideLeaseId?: (SideLeaseId | null) };

/**
 * The reply to a search. Search spans sessions, so its endings name only the machine.
 */
export type SearchResponse = ({ body: SearchBody; kind: "ok" } | { ending: MachineReadEnding; kind: "ending" });

/**
 * One Router-held, short-lived search result set a reader pages through.
 */
export type SearchResultId = string;

/**
 * A new search, or the next page of a result set the Router still holds.
 */
export type SearchSelector = ({ kind: "words"; words: SearchWords } | { fromHit: number; kind: "next"; resultId: SearchResultId });

export type SearchWords = string;

export type SessionAccountSwitchOutcome = ({ fromProfileId?: (string | null); kind: "switched"; switchId: string; toLabel: string; toProfileId: string; warnings: Array<AccountSwitchWarning> } | { kind: "accepted"; phase: AccountSwitchPhase; switchId: string; warnings: Array<AccountSwitchWarning> } | { kind: "waitingForLock"; reason: string; switchId: string } | { kind: "rolledBack"; reason: string; restoredProfileId: string; switchId: string } | { kind: "rollbackPending"; reason: string; switchId: string } | { code: AccountSwitchRefusalCode; kind: "refused" });

export type SessionAccountSwitchState = ({ kind: "idle" } | { kind: "switching"; phase: AccountSwitchPhase; switchId: string; targetProfileId: string } | { fromProfileId: string; kind: "rollbackPending"; reason: string; requestId: string; switchId: string; timing: AccountSwitchTiming; toProfileId: string });

export type SessionActions = { attach: ActionAvailability; changeSettings: ActionAvailability; compact: ActionAvailability; findFiles: ActionAvailability; fork: ActionAvailability };

export type SessionBody = ({ kind: "notice"; text: string } | { kind: "settingChange"; text: string } | { kind: "usage"; reading: UsageReading } | { fullBytes: DecimalCount; kind: "oversizedNotice"; originalKind: string } | { kind: "other"; sourceKind: string; text?: (string | null) });

export type SessionCapabilities = { accountSwitchSupported?: (boolean | null); agentProgram: AgentProgram; agentVersion?: (string | null); attachments: AttachmentLimits; can: SessionActions; commands: Array<AgentCommand>; current: SessionChoices; currentAccountLabel?: (string | null); models: Array<AgentModel>; modes: Array<AgentMode>; skills: Array<AgentSkill>; skillsNote?: (SkillsNote | null); state: AgentLoadState; workingDirectory?: (string | null) };

export type SessionChoices = { effort?: (string | null); mode?: (string | null); model?: (string | null) };

export type SessionEventEncoding = "plainJson";

/**
 * What a saved event says. The session log adds its own event kinds beside these.
 */
export type SessionEventPayload = ({ item: Item; kind: "item" } | { kind: "receiptStep" } | { kind: "receiptStatus"; status: CommandReceiptStatus } | { kind: "titleChanged"; title: string } | { kind: "accountStateChanged"; payload: AccountStateChangedPayload } | { kind: "turnChanged"; outcome?: (TurnOutcome | null); state: TurnState; turnId: TurnId } | { kind: "approvalsChanged"; turnId?: (TurnId | null) });

/**
 * One saved event of a session's log.
 */
export type SessionEventRecord = { encoding: SessionEventEncoding; formatVersion: number; payload: SessionEventPayload; requestId: string };

/**
 * One agent conversation, as its provider (Claude Code, Codex) minted it:
 * stored as given, 1 to 4096 UTF-8 bytes without NUL.
 */
export type SessionId = string;

/**
 * One operation on a session, made by the caller before it sends, so a repeat can be recognised.
 */
export type SessionOperationId = string;

/**
 * The last event a reader applied, as the Router issued it.
 */
export type SessionPosition = ({ event: IssuedPosition; historyId: HistoryId; kind: "savedHistory" } | { event: IssuedPosition; kind: "inMemoryRun"; routerRunId: RouterRunId });

/**
 * The address every session read call names: the Router install holding the session, the
 * provider's session id, and the attachment generation the caller last saw.
 */
export type SessionReadAddress = { attachmentGeneration: AttachmentGeneration; machineId: MachineId; sessionId: SessionId };

/**
 * How a session-targeted read ended. `Refused` says nothing about the session.
 */
export type SessionReadEnding = ({ kind: "refused" } | { ending: AuthorizedSessionEnding; kind: "authorized" });

/**
 * Whether the session is running or only saved.
 */
export type SessionReadiness = ({ historyId: HistoryId; kind: "live"; routerRunId: RouterRunId; savedHead: IssuedPosition } | { historyId: HistoryId; kind: "savedNotLoaded"; savedHead: IssuedPosition });

/**
 * The one session address (owner, 2026-11-18): the Router install that holds
 * the session, by its machine id, and the provider's session id. Used on the
 * wire, at central and by agents. It has no endpoint: which harness holds a
 * session is the Router's own business.
 */
export type SessionRef = { machineId: MachineId; sessionId: SessionId };

/**
 * An authorized request that named something inside the session the Router cannot answer.
 */
export type SessionTargetError = ({ kind: "itemTooLarge"; neededBytes: number } | { kind: "hitExpired" });

export type SettingReason = ("notOpen" | "notOffered" | "needsApproval" | "agentRefused" | "turnRunning" | "notKnown");

export type SettingRefusal = { detail: string; reason: SettingReason; setting: ClientSetting };

export type SettingsChange = { applied: SessionChoices; current: SessionChoices; refused?: (SettingRefusal | null) };

export type SettingsChangeRequest = { address: SessionReadAddress; effort?: (string | null); mode?: (string | null); model?: (string | null); readVersion: ReadContractVersion };

export type SettingsChangeResponse = (SettingsChange | ClientEnding);

/**
 * A whole body's SHA-256, as 64 lower-case hex digits.
 */
export type Sha256Hex = string;

export type SideLeaseId = string;

export type SideQuestionCancelRequest = { address: SessionReadAddress; readVersion: ReadContractVersion; requestId: RequestId };

export type SideQuestionFailureReason = ("timedOut" | "cancelled" | "endedUnknown" | "providerFailed");

export type SideQuestionRefusalReason = ("notOfferedByAgent" | "chatNotLoaded" | "busy");

export type SideQuestionReply = ({ outcome: "answered"; text: string } | { outcome: "running" } | { outcome: "refused"; reason: SideQuestionRefusalReason } | { outcome: "failed"; reason: SideQuestionFailureReason });

export type SideQuestionRequest = { address: SessionReadAddress; question: string; readVersion: ReadContractVersion; requestId: RequestId };

export type SideQuestionResponse = (SideQuestionReply | ClientEnding);

export type SideQuestionStatusRequest = { address: SessionReadAddress; readVersion: ReadContractVersion; requestId: RequestId };

export type SkillsNote = ("agentDoesNotTellThemApart" | "unreadable");

/**
 * The Router's UUIDv7 for one prompt being sent in pieces (daemon-gateway-tui D18).
 */
export type StageId = string;

/**
 * The reply to begin, append and cancel. "Staging" is not "received" (R60).
 */
export type StageResponse = ({ attachmentId: AttachmentId; bytes: number; expiresAtMs: number; kind: "attachmentStored" } | { address: SessionReadAddress; expiresAtMs: number; kind: "staging"; receivedBytes: number; stageId: StageId } | { address: SessionReadAddress; kind: "cancelled"; stageId: StageId } | { kind: "command"; response: CommandResponse });

/**
 * Which verb a staged prompt is sent with; `Auto` is resolved at finalize (R74).
 */
export type StagedVerb = ({ kind: "attachment" } | { kind: "auto" } | { expectedIdleState: ExpectedIdleState; kind: "explicitStart" } | { kind: "explicitSteer"; targetTurnId: TurnId } | { kind: "queue" });

/**
 * Why an authorized reader must take a fresh cut instead of continuing.
 */
export type StartAgainReason = ("pinExpired" | "historyReplaced" | "runRestarted" | "attachmentChanged" | "positionUnknown");

export type StartAgent = { agentProgram: AgentProgram; catalogue: Catalogue; endpoint: AgentEndpoint; models: Array<AgentModel>; modes: Array<AgentMode> };

export type StartOptions = { agents: Array<StartAgent>; folders: Array<string>; foldersTruncated: boolean };

export type StartOptionsRequest = { readVersion: ReadContractVersion; workspaceId: WorkspaceId };

export type StartOptionsResponse = (StartOptions | ClientEnding);

export type ToolAction = ({ kind: "notReported" } | { command: BoundedText; folder?: (BoundedText | null); kind: "shell" } | { changes: Array<FileChange>; kind: "fileChange"; omittedChanges?: (DecimalCount | null) } | { kind: "fileRead"; lines?: (LineRange | null); path: string } | { kind: "search"; over: SearchOver; query: string } | { kind: "fetch"; url: string } | { child?: (SessionRef | null); description?: (string | null); kind: "subAgent" } | { input: RawInput; kind: "other" });

export type ToolCall = { action: ToolAction; kind: ToolKind; locations: Array<FileLocation>; omittedLocations?: (DecimalCount | null); sourceName?: (BoundedText | null); state: ToolState; title?: (BoundedText | null) };

export type ToolKind = ("read" | "edit" | "delete" | "move" | "search" | "execute" | "think" | "fetch" | "other");

export type ToolState = ({ kind: "pending" } | { kind: "running"; outputSoFar?: (BoundedText | null) } | { exitCode?: (number | null); kind: "completed"; output?: (BoundedText | null) } | { exitCode?: (number | null); kind: "failed"; message?: (BoundedText | null); output?: (BoundedText | null) } | { kind: "declined"; message?: (BoundedText | null) });

/**
 * The name of a turn to which an item belongs.
 */
export type TurnId = string;

export type TurnOutcome = "lost";

export type TurnState = ("running" | "ended" | "interrupted");

/**
 * Why an authorized read cannot be answered now; the reader may retry later.
 */
export type UnavailableReason = ("recovering" | "storeUnavailable" | "authorityUnavailable");

export type UsageAmount = ({ capacity?: (DecimalCount | null); kind: "count"; value: DecimalCount } | { amount: MoneyAmount; currency: MoneyCurrency; kind: "money" });

export type UsageMetric = ({ kind: "contextUsed" } | { kind: "inputTokens" } | { kind: "outputTokens" } | { kind: "reasoningTokens" } | { kind: "cacheReadTokens" } | { kind: "cacheWriteTokens" } | { kind: "cost" } | { kind: "other"; sourceName: string });

export type UsageReading = { amount: UsageAmount; metric: UsageMetric; scope: UsageScope };

export type UsageScope = ("turn" | "session");

export type UserBody = { bodyRef?: (LargeBodyRef | null); displayAlias?: (string | null); kind: "message"; sender: string; text: BoundedText };

/**
 * What the log saw at the pinned event, beside the authority's current list.
 */
export type WaitingApprovalsBody = { asOf: IssuedPosition; authority: AuthorityWaitingList; historyId: HistoryId; observed: Array<ObservedWait>; pinId: PinId };

/**
 * The caller's request for the waits open at an existing pin's event.
 */
export type WaitingApprovalsRequest = { address: SessionReadAddress; pinId: PinId; readVersion: ReadContractVersion; sideLeaseId?: (SideLeaseId | null) };

/**
 * The reply to a session-targeted read call carrying the body type `Body`.
 */
export type WaitingApprovalsResponse = ({ address: SessionReadAddress; body: WaitingApprovalsBody; kind: "ok"; unreadableWaiting?: (number | null); waitingPrompts: Array<WaitingPromptSummary> } | { address: SessionReadAddress; error: SessionTargetError; kind: "targetError" } | { ending: SessionReadEnding; kind: "ending" } | { ending: MachineReadEnding; kind: "preTargetEnding" });

/**
 * Whether a waiting prompt runs when its turn comes, or waits until someone acts.
 */
export type WaitingPromptState = (("cannotBeSent" | "mayHaveBeenSent") | "queued" | "paused");

/**
 * A prompt waiting in the session's queue, with the id and version a change must name
 * (R58, R67, R72). Read from the log at the same cut as the reply it rides in.
 */
export type WaitingPromptSummary = { displayAlias?: (string | null); order: number; preview: BoundedText; reason?: (WaitingReason | null); requestId: RequestId; state: WaitingPromptState; version: number };

export type WaitingReason = ("turnRunning" | "stopSettling" | "accountSwitching" | "recordingBehind" | "centralUnavailable" | "textUnreadable" | "stopped" | "sessionClosed" | "restarted" | "agentGone" | "confirmNeeded" | "behindHeld" | "contentUnsupported" | "textDamaged" | "senderMayNotDrive" | "mayHaveBeenSent");

/**
 * One workspace in central's directory.
 */
export type WorkspaceId = string;
