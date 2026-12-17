import { rpcCall } from '../../core/rpc.js';
import { setStatusText, setVersion } from './slice.js';
import { setEndpointList } from '../endpoints/slice.js';
import { setShareStatus } from '../share/slice.js';

export function initWorkspace() {
  return async (dispatch) => {
    try {
      const [ping, endpoints, shareStatus] = await Promise.all([
        rpcCall('engine/ping', {}).catch(() => null),
        rpcCall('map/listEndpoints', {}),
        rpcCall('share/status', {}).catch(() => ({ active: false })),
      ]);
      if (ping && ping.version) {
        dispatch(setVersion(ping.version));
      }
      const list = endpoints || [];
      dispatch(setEndpointList(list));
      dispatch(setShareStatus(shareStatus || { active: false }));
      dispatch(setStatusText(`${list.length} endpoints indexed`));
    } catch (err) {
      dispatch(setStatusText(`Not indexed: ${err.message}`));
    }
  };
}

export function exportOpenApi() {
  return async () => {
    const spec = await rpcCall('contract/exportOpenApi', {});
    const blob = new Blob([JSON.stringify(spec, null, 2)], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'openapi.json';
    a.click();
  };
}
