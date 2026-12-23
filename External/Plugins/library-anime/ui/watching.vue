<template>
  <Column class="page">
    <AssetGrid v-if="!query || query.count > 0" class="grid" />
    <Column v-else class="empty">
      <Text class="title">没有看到一半的分集</Text>
      <Text class="hint">打开一集，看过一部分再离开，就会列在这里。</Text>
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
