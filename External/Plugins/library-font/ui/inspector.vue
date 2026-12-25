<template>
  <Column class="facts">
    <Row v-if="asset.fields.family" class="row">
      <Text class="label">字族</Text>
      <Text class="value">{{ text(asset.fields.family) }}</Text>
    </Row>
    <Row v-if="asset.fields.style" class="row">
      <Text class="label">样式</Text>
      <Text class="value">{{ text(asset.fields.style) }}</Text>
    </Row>
    <Row v-if="asset.fields.weight" class="row">
      <Text class="label">字重</Text>
      <Text class="value">{{ asset.fields.weight }}</Text>
    </Row>
    <Row v-if="asset.fields.variable" class="row">
      <Text class="label">可变</Text>
      <Text class="value">一个文件里有多种字重或宽窄</Text>
    </Row>
    <Row v-if="asset.fields.glyphCoverage" class="row">
      <Text class="label">收字</Text>
      <Text class="value">{{ count(asset.fields.glyphCoverage) }} 个</Text>
    </Row>
    <Row v-if="asset.fields.scripts" class="row">
      <Text class="label">文字</Text>
      <Text class="value">{{ text(asset.fields.scripts) }}</Text>
    </Row>
    <Row v-if="asset.fields.foundry" class="row">
      <Text class="label">厂商</Text>
      <Text class="value">{{ text(asset.fields.foundry) }}</Text>
    </Row>
    <Row v-if="asset.fields.version" class="row">
      <Text class="label">版本</Text>
      <Text class="value">{{ asset.fields.version }}</Text>
    </Row>
    <Row v-if="asset.fields.license" class="row">
      <Text class="label">许可</Text>
      <Text class="value">{{ text(asset.fields.license) }}</Text>
    </Row>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-sm); }
.row { width: 100%; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.value { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; color: var(--text); font-size: 13px; }
</style>
