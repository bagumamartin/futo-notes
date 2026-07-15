export function roundedTapPoint(rect) {
  return {
    x: Math.round((rect.left + rect.right) / 2),
    y: Math.round((rect.top + rect.bottom) / 2),
  };
}

export function hasCheckboxGeometry(state) {
  return (state.checkboxes?.length ?? 0) >= 1;
}

export function hasListGeometry(state) {
  return (state.bullets?.length ?? 0) >= 3;
}
