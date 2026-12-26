<template>
  <Column class="facts">
    <Text v-if="asset.fields.contents" class="line">{{ text(asset.fields.contents) }}</Text>
    <Text v-else-if="asset.fields.contentKinds" class="line">{{ text(asset.fields.contentKinds) }}</Text>
    <Text v-if="asset.fields.totalExpandedSize && asset.fields.entryCount" class="line">一共 {{ count(asset.fields.entryCount) }} 个文件，解开 {{ size(asset.fields.totalExpandedSize) }}</Text>
    <Text v-else-if="asset.fields.totalExpandedSize" class="line">解开 {{ size(asset.fields.totalExpandedSize) }}</Text>
    <Text v-if="asset.fields.hasPassword && asset.fields.contents" class="line">有密码</Text>
    <Text v-else-if="asset.fields.hasPassword" class="line">里面的文件名也加了密，要输密码才看得到。</Text>
    <Text v-if="asset.fields.splitNumber" class="line">{{ asset.fields.splitSet }} 的第 {{ asset.fields.splitNumber }} 卷</Text>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-xs); }
.line { width: 100%; color: var(--text-muted); font-size: 13px; }
</style>
