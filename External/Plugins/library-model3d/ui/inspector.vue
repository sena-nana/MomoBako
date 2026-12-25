<template>
  <Column class="facts">
    <Row v-if="asset.fields.format" class="row">
      <Text class="label">格式</Text>
      <Text class="value">{{ text(asset.fields.format) }}</Text>
    </Row>
    <Row v-if="asset.fields.dimensions" class="row">
      <Text class="label">尺寸</Text>
      <Text class="value">{{ text(asset.fields.dimensions) }}</Text>
    </Row>
    <Row v-if="asset.fields.polygonCount" class="row">
      <Text class="label">面数</Text>
      <Text class="value">{{ count(asset.fields.polygonCount) }}</Text>
    </Row>
    <Row v-if="asset.fields.vertexCount" class="row">
      <Text class="label">顶点</Text>
      <Text class="value">{{ count(asset.fields.vertexCount) }}</Text>
    </Row>
    <Row v-if="asset.fields.materials" class="row">
      <Text class="label">材质</Text>
      <Text class="value">{{ text(asset.fields.materials) }}</Text>
    </Row>
    <Row v-if="asset.fields.textures" class="row">
      <Text class="label">贴图</Text>
      <Text class="value">{{ text(asset.fields.textures) }}</Text>
    </Row>
    <Row v-if="asset.fields.rigged" class="row">
      <Text class="label">骨骼</Text>
      <Text class="value">有</Text>
    </Row>
    <Row v-if="asset.fields.animations" class="row">
      <Text class="label">动画</Text>
      <Text class="value">{{ text(asset.fields.animations) }}</Text>
    </Row>
    <Row v-if="asset.fields.unit" class="row">
      <Text class="label">单位</Text>
      <Text class="value">{{ text(asset.fields.unit) }}</Text>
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
