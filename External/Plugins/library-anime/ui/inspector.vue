<template>
  <Column class="facts">
    <Row v-if="asset.fields.title" class="row">
      <Text class="label">标题</Text>
      <Text class="value">{{ text(asset.fields.title) }}</Text>
    </Row>
    <Row v-if="asset.fields.seasonTitle" class="row">
      <Text class="label">季</Text>
      <Text class="value">{{ text(asset.fields.seasonTitle) }}</Text>
    </Row>
    <Row v-if="asset.fields.episodeNumber" class="row">
      <Text class="label">集数</Text>
      <Text class="value">第 {{ asset.fields.episodeNumber }} 集</Text>
    </Row>
    <Row v-if="asset.fields.episodeTitle" class="row">
      <Text class="label">本集标题</Text>
      <Text class="value">{{ text(asset.fields.episodeTitle) }}</Text>
    </Row>
    <Row v-if="asset.fields.airDate" class="row">
      <Text class="label">放送</Text>
      <Text class="value">{{ date(asset.fields.airDate) }}</Text>
    </Row>
    <Row v-if="asset.fields.fansubGroup" class="row">
      <Text class="label">字幕组</Text>
      <Text class="value">{{ text(asset.fields.fansubGroup) }}</Text>
    </Row>
    <Row v-if="asset.fields.resolution" class="row">
      <Text class="label">分辨率</Text>
      <Text class="value">{{ text(asset.fields.resolution) }}</Text>
    </Row>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-sm); }
.row { width: 100%; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.value { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; color: var(--text); font-size: 13px; }
</style>
