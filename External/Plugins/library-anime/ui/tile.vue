<template>
  <Column class="tile">
    <AssetImage class="cover" :asset="asset" />
    <Text v-if="asset.fields.episodeNumber" class="episode">第 {{ asset.fields.episodeNumber }} 集</Text>
    <Column v-if="asset.fields.title" class="caption">
      <Text class="title">{{ asset.fields.title }}</Text>
      <Text v-if="asset.fields.episodeTitle" class="line">{{ asset.fields.episodeTitle }}</Text>
    </Column>
    <Progress v-if="asset.progress" class="progress" :value="asset.progress" :max="100" :thickness="3" />
  </Column>
</template>

<style>
.tile { position: relative; width: 100%; height: 100%; }
.cover { position: absolute; top: 0; right: 0; bottom: 0; left: 0; }
.episode {
  position: absolute;
  top: var(--space-sm);
  left: var(--space-sm);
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
.progress { position: absolute; right: 0; bottom: 0; left: 0; }
</style>
