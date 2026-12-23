<template>
  <Column class="page">
    <AssetGrid v-if="!query || query.count > 0" class="grid" />
    <Column v-else class="empty">
      <Text class="title">没有缺集的系列</Text>
      <Text class="hint">集数填好以后，中间断开的编号会列在这里。</Text>
    </Column>
  </Column>
</template>

<style>
.page { width: 100%; height: 100%; }
.grid { flex-grow: 1; flex-shrink: 1; min-height: 0; width: 100%; }
.empty { width: 100%; height: 100%; align-items: center; justify-content: center; gap: var(--space-xs); }
.title { color: var(--text); font-size: 15px; font-weight: 600; }
.hint { color: var(--text-muted); font-size: 13px; }
</style>
