<script lang="ts">
	import DeviceList from '#lib/components/DeviceList.svelte';
	import { session } from '#lib/session.ts';
	import { t } from '@kinovna/core';
	import { Card, PageHeader } from '@kinovna/ui';

</script>

<svelte:head><title>{t('devices.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('devices.title')} description={t('devices.description')} />
<Card><DeviceList all /></Card>
