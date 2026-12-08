import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import centralHalf from './deliverables/del-18-central-half-of-the-contract.ts';
import signInTrust from './deliverables/del-01-sign-in-trust-and-stamp.ts';
import transactionAndAlarm from './deliverables/del-02-transaction-and-checked-alarm.ts';
import machineLogin from './deliverables/del-03-machine-login.ts';
import fleetEngineNames from './deliverables/del-06-fleet-engine-names.ts';
import wireTypes from './deliverables/del-07-wire-types-for-typescript.ts';
import workspaceList from './deliverables/del-08-workspace-list-route.ts';
import engineStatementsChecked from './deliverables/del-09-engine-administration-statements-checked.ts';
import allowanceRecordKind from './deliverables/del-10-allowance-record-kind-on-the-wire.ts';
import nativeGuard from './deliverables/del-11-native-guard-covers-every-central-crate.ts';
import verificationTestsNoWallClock from './deliverables/del-12-verification-tests-no-wall-clock.ts';
import engineOwnerLoads from './deliverables/del-13-engine-owner-load-statements-checked.ts';
import directMarkRecheck from './deliverables/del-14-direct-mark-recheck-seeks-the-message.ts';
import engineOwnedDueTable from './deliverables/del-15-engine-owned-due-table.ts';
import changeRecordReader from './deliverables/del-16-change-record-reader.ts';
import machineLoginOnMain from './deliverables/del-17-machine-login-on-main.ts';

export default defineDelivery(design, [
  { deliverable: centralHalf },
  { deliverable: signInTrust },
  { deliverable: transactionAndAlarm },
  { deliverable: machineLogin, blockedBy: ['DEL-01', 'DEL-10', 'DEL-16'] },
  { deliverable: fleetEngineNames, blockedBy: ['DEL-02'] },
  { deliverable: wireTypes, blockedBy: ['DEL-01'] },
  { deliverable: workspaceList, blockedBy: ['DEL-01'] },
  { deliverable: engineStatementsChecked, blockedBy: ['DEL-02'] },
  { deliverable: allowanceRecordKind, blockedBy: ['DEL-07'] },
  { deliverable: nativeGuard },
  { deliverable: verificationTestsNoWallClock },
  { deliverable: engineOwnerLoads, blockedBy: ['DEL-09'] },
  { deliverable: directMarkRecheck, blockedBy: ['DEL-18'] },
  { deliverable: engineOwnedDueTable, blockedBy: ['DEL-13'] },
  { deliverable: changeRecordReader },
  { deliverable: machineLoginOnMain, blockedBy: ['DEL-16', 'DEL-03'] },
], { lead: "mac-lead" });
