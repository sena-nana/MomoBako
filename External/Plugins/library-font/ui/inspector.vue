<template>
  <Column class="facts">
    <Text v-if="asset.fields.foundry && asset.fields.version" class="line">{{ text(asset.fields.foundry) }}，{{ asset.fields.version }} 版</Text>
    <Text v-else-if="asset.fields.foundry" class="line">{{ text(asset.fields.foundry) }}</Text>
    <Text v-else-if="asset.fields.version" class="line">{{ asset.fields.version }} 版</Text>
    <Text v-if="asset.fields.scripts" class="line">{{ text(asset.fields.scripts) }}</Text>
    <Text v-if="asset.fields.license" class="line">{{ text(asset.fields.license) }}</Text>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-xs); }
.line { width: 100%; color: var(--text-muted); font-size: 13px; }
</style>
