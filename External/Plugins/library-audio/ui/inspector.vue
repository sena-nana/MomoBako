<template>
  <Column class="facts">
    <Row v-if="asset.fields.artist" class="row">
      <Text class="label">艺术家</Text>
      <Text class="value">{{ asset.fields.artist }}</Text>
    </Row>
    <Row v-if="asset.fields.album" class="row">
      <Text class="label">专辑</Text>
      <Text class="value">{{ asset.fields.album }}</Text>
    </Row>
    <Row v-if="asset.fields.trackNumber" class="row">
      <Text class="label">音轨</Text>
      <Text class="value">{{ asset.fields.trackNumber }}</Text>
    </Row>
    <Row v-if="asset.fields.durationMs" class="row">
      <Text class="label">时长</Text>
      <Text class="value">{{ duration(asset.fields.durationMs) }}</Text>
    </Row>
    <Row v-if="asset.fields.codec" class="row">
      <Text class="label">编码</Text>
      <Text class="value">{{ asset.fields.codec }}</Text>
    </Row>
    <Row v-if="asset.fields.genre" class="row">
      <Text class="label">流派</Text>
      <Text class="value">{{ asset.fields.genre }}</Text>
    </Row>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-sm); }
.row { width: 100%; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.value { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; color: var(--text); font-size: 13px; }
</style>
