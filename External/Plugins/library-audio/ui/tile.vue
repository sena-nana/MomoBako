<template>
  <Column class="tile">
    <AssetImage class="cover" :asset="asset" />
    <Text v-if="asset.fields.durationMs" class="length">{{ duration(asset.fields.durationMs) }}</Text>
    <Column v-if="asset.fields.artist" class="caption">
      <Text class="title">{{ asset.fields.artist }}</Text>
      <Text v-if="asset.fields.album" class="line">{{ asset.fields.album }}</Text>
    </Column>
  </Column>
</template>

<style>
.tile { position: relative; width: 100%; height: 100%; }
.cover { position: absolute; top: 0; right: 0; bottom: 0; left: 0; }
.length {
  position: absolute;
  top: var(--space-sm);
  right: var(--space-sm);
  padding: var(--space-xxs) var(--space-md);
  border-radius: var(--radius-sm);
  background: var(--bg-elev);
  color: var(--text);
  font-size: 12px;
}
.caption {
  position: absolute;
  right: 0;
  bottom: 0;
  left: 0;
  padding: var(--space-sm) var(--space-md);
  background: var(--bg-elev);
}
.title { color: var(--text); font-size: 12px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.line { color: var(--text-muted); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
</style>
