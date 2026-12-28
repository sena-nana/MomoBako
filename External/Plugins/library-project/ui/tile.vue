<template>
  <Column class="tile">
    <Column class="words">
      <Text class="title">{{ asset.fields.title || asset.name }}</Text>
      <Text v-if="asset.fields.summary" class="summary">{{ asset.fields.summary }}</Text>
    </Column>
    <ShareBar v-if="asset.fields.languages" :parts="asset.fields.languages" />
  </Column>
</template>

<style>
.tile { width: 100%; height: 100%; padding: var(--space-xl); gap: var(--space-md); overflow: hidden; background: var(--bg-subtle); justify-content: space-between; }
.words { width: 100%; min-height: 0; flex: 1; gap: var(--space-xs); overflow: hidden; }
.title { width: 100%; color: var(--text); font-size: 15px; font-weight: 700; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.summary { width: 100%; color: var(--text-muted); font-size: 12px; line-height: 1.6; }
</style>
