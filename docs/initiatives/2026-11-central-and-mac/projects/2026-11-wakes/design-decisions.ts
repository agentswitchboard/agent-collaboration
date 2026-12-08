import { defineChoice } from './design-sdk.generated.ts';

export default [
  defineChoice({
    id: 'D1',
    title: 'Ledger #2: sessions before wakes (target admission and D57 register order)',
    sources: [
      {
        href: 'index.html#D1-source',
        excerpt: 'Sessions before wakes',
      },
    ],
    question: 'Setting a wake for another session currently fails unless that session is registered in Central actor identity. Should D57 single-call session registration land before cross-session wakes, or should wakes use machine-level admission first?',
    options: [
      {
        id: 'sessions-d57-before-wakes',
        title: 'Land D57 session registration first so cross-session wakes validate real Central session identities',
      },
      {
        id: 'machine-admission-before-sessions',
        title: 'Allow wakes to address enrolled machines before sessions/DEL-01 lands, matching direct message admission',
      },
    ],
    recommended: {
      option: 'sessions-d57-before-wakes',
      by: {
        alias: 'initiative-lead',
        role: 'lead',
      },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-28',
      chosen: 'sessions-d57-before-wakes',
      decision: 'Land D57 session registration first so cross-session wakes validate real Central session identities',
      source: {
        href: 'index.html#D1',
        excerpt: 'Land D57 session registration first so cross-session wakes validate real Central session identities'
      }
    },
  }),
  defineChoice({
    id: 'D2',
    title: 'Ledger #3: wakes scope for the core base (S4a d5-d10, map 6.1/6.2, migration, and local wake clause)',
    sources: [
      {
        href: 'index.html#D2-source',
        excerpt: 'What wakes means in level 1',
      },
    ],
    question: 'What exact wake scope is required for the core base: the full 11 S4a operations (d5 through d10) with jiff 1, CO1-CO2, and cache keep-warm on Central, or a minimal self-wake slice first while keeping local wakes retired?',
    options: [
      {
        id: 'full-s4a-and-keep-warm',
        title: 'Ship the full Central-to-Mac wake delivery offer, all 11 S4a ops (d5-d10), jiff 1, CO1-CO2, and cache keep-warm in DEL-02',
      },
      {
        id: 'minimal-wake-delivery-first',
        title: 'Ship Central-to-Mac wake delivery offer plus set/list/show/cancel first, and follow with remaining S4a ops and keep-warm',
      },
      {
        id: 'restore-local-wakes-temporarily',
        title: 'Re-enable local Mac wakes temporarily under f4 R2 until full Central wakes and schedules land',
      },
    ],
    recommended: {
      option: 'full-s4a-and-keep-warm',
      by: {
        alias: 'initiative-lead',
        role: 'lead',
      },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-11-28',
      chosen: 'full-s4a-and-keep-warm',
      decision: 'Ship the full Central-to-Mac wake delivery offer, all 11 S4a ops (d5-d10), jiff 1, CO1-CO2, and cache keep-warm in DEL-02',
      source: {
        href: 'index.html#D2-answer',
        excerpt: 'cache warm is by provider (harness or provider).\n\nso it shodu be configkurable per entity somehhow weiht defaults taht are overable. t his is a good usecase for configuaration but maybe acrss machiens so what si reocmmend? a migraiton with cod edefaults?\n\nmaybe on start of rotuer fresh defaults are gotten from rokuter?',
        verbatim: true
      }
    },
  }),
] as const;
