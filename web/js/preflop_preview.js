// Published strategies and measured accuracy have independent generations.
export function publishedIteration(status) {
  return Number.isInteger(status?.published_iteration) ? status.published_iteration : (status?.iteration || 0);
}
export function publicationKey(status) {
  return `${publishedIteration(status)}:${status?.accuracy_iteration ?? ''}:${status?.stop_reason || ''}`;
}
export function publicationLabel(publication) {
  if (!publication) return '';
  const iteration = publication.published_iteration;
  if (iteration < 2) return 'Preparing a learned strategy preview';
  if (publication.converged) return `Target reached at iteration ${iteration} (preflop approximation)`;
  const measured = publication.accuracy_iteration;
  const gap = Number.isFinite(publication.gap_total) ? publication.gap_total.toFixed(4) : null;
  const accuracy = measured == null ? 'accuracy not measured'
    : `gap ${gap ?? '?'} bb measured at iteration ${measured}`;
  return `Preview · iteration ${iteration} · ${accuracy}`;
}
// The PREVIEW tag above the chart marks ranges that can still move. A solve that
// reached its target needs none: the gap chip already shows it.
export function isPreview(publication) {
  return !!publication && !publication.converged;
}
/** The tag's tooltip: what the word means, then the round and the gap. */
export function previewTip(publication) {
  return `These ranges can still move: the solve has not reached its target.\n${publicationLabel(publication)}.`;
}
export function solveCompletionLabel(status) {
  if (status.stop_reason === 'target_reached') return 'Target gap reached';
  if (status.stop_reason === 'iteration_limit') return 'Iteration limit reached · target not reached';
  if (status.stop_reason === 'stopped') return 'Stopped before the target gap · you keep the strategy it had, and RE-SOLVE carries on from there';
  if (status.opened) return 'Opened from a save';
  if (status.state === 'stopped') return 'Stopped · current strategy retained';
  return 'Run complete · check the measured gap';
}

export function supportsEarlyPreview(capabilities) {
  return capabilities?.early_preview_v1 === true;
}
export function earlyPreviewRequest(options, checked, supported) {
  const request = { ...options };
  delete request.early_preview;
  if (checked === true && supported === true) request.early_preview = true;
  return request;
}
export function exportPublicationLabel(publication) {
  return publication ? `Preflop source: ${publicationLabel(publication)}. These imported ranges stay fixed while Preflop Lab continues.` : '';
}
