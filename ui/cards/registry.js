// cardRegistry — decoupled tool/event card dispatcher with safe fallback to GenericStepCard.

import { renderGenericStepCard } from "./generic-step-card.js";
import { renderSpecialistDelegationCard } from "./specialist-card.js";
import { renderGuardianCard } from "./guardian-card.js";
import { renderApprovalCard } from "./approval-card.js";
import { renderDeliverablesCard } from "./deliverables-card.js";

export const cardRegistry = {
  generic_step: renderGenericStepCard,
  filter_forge: renderGenericStepCard,
  specialist_delegation: renderSpecialistDelegationCard,
  guardian_audit: renderGuardianCard,
  guardian_veto: renderGuardianCard,
  approval_gate: renderApprovalCard,
  deliverables: renderDeliverablesCard,
};

export function renderCardByKind(kind, entry, density = "standard", ctx = {}) {
  const renderer = cardRegistry[kind] || renderGenericStepCard;
  return renderer(entry, density, ctx);
}
