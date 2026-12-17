import { rpcCall } from '../../core/rpc.js';
import { setHistoryItems } from './slice.js';

export function refreshHistory() {
  return async (dispatch) => {
    try {
      const items = await rpcCall('http/history', {});
      dispatch(setHistoryItems(items || []));
    } catch (_) {
      /* ignore transient history fetch errors */
    }
  };
}
