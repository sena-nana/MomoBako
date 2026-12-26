<template>
  <Column class="tile">
    <AssetImage v-if="asset.fields.previewEntries" class="cover" :asset="asset" />
    <Column v-else-if="asset.fields.packingNames" class="list">
      <Row v-for="(name, at) in asset.fields.packingNames" :key="at" class="item">
        <Text class="name">{{ name }}</Text>
        <Text class="detail">{{ asset.fields.packingDetails[at] }}</Text>
      </Row>
      <Text v-if="asset.fields.totalExpandedSize" class="total">共 {{ count(asset.fields.entryCount) }} 个，解开 {{ size(asset.fields.totalExpandedSize) }}</Text>
      <Text v-else class="total">共 {{ count(asset.fields.entryCount) }} 个</Text>
    </Column>
    <AssetImage v-else-if="!asset.fields.archiveFormat && !asset.fields.splitNumber" class="cover" :asset="asset" />
    <Column v-else class="list">
      <Text v-if="asset.fields.archiveFormat" class="total">{{ asset.fields.archiveFormat }}</Text>
      <Text v-if="asset.fields.hasPassword" class="total">有密码</Text>
      <Text v-else-if="asset.fields.splitNumber" class="total">第 {{ asset.fields.splitNumber }} 卷</Text>
    </Column>
    <Text v-if="asset.fields.previewEntries && asset.fields.contents[1]" class="badge">{{ count(asset.fields.entryCount) }} 个文件</Text>
    <Text v-else-if="asset.fields.previewEntries" class="badge">{{ asset.fields.contents[0] }}</Text>
  </Column>
</template>

<style>
.tile { position: relative; width: 100%; height: 100%; overflow: hidden; background: var(--bg-subtle); }
.cover { position: absolute; top: 0; right: 0; bottom: 0; left: 0; }
.list { width: 100%; padding: var(--space-xl); gap: var(--space-md); }
.item { width: 100%; align-items: center; justify-content: space-between; gap: var(--space-md); }
.name { flex: 1; min-width: 0; color: var(--text); font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.detail { color: var(--text-muted); font-size: 12px; white-space: nowrap; }
.total { width: 100%; color: var(--text-muted); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.badge {
  position: absolute;
  right: var(--space-sm);
  bottom: var(--space-sm);
  padding: var(--space-xxs) var(--space-md);
  border-radius: var(--radius-sm);
  background: var(--bg-elev);
  color: var(--text);
  font-size: 12px;
}
</style>
