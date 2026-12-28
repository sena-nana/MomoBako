<template>
  <Column class="facts">
    <Text v-if="asset.fields.polygonCount && asset.fields.materials" class="line">{{ count(asset.fields.polygonCount) }} 个面，{{ count(asset.fields.materials) }} 种材质</Text>
    <Text v-else-if="asset.fields.polygonCount" class="line">{{ count(asset.fields.polygonCount) }} 个面</Text>
    <Text v-if="asset.fields.rigged && asset.fields.animations" class="line">有骨骼，动画：{{ text(asset.fields.animations) }}</Text>
    <Text v-else-if="asset.fields.rigged" class="line">有骨骼，没有动画</Text>
    <Text v-else-if="asset.fields.animations" class="line">没有骨骼，动画：{{ text(asset.fields.animations) }}</Text>
    <Text v-else-if="asset.fields.rigged === false" class="line">没有骨骼和动画</Text>
    <Text v-if="asset.fields.license" class="line">{{ text(asset.fields.license) }}</Text>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-xs); }
.line { width: 100%; color: var(--text-muted); font-size: 13px; }
</style>
