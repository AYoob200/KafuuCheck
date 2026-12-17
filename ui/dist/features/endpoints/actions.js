import { rpcCall } from '../../core/rpc.js';
import { selectEndpointLoaded, selectEndpointStart } from './slice.js';
import { refreshHistory } from '../history/actions.js';

export function selectEndpoint(endpointId) {
  return async (dispatch) => {
    dispatch(selectEndpointStart(endpointId));
    const [spec, flowMap] = await Promise.all([
      rpcCall('api/getEndpointSpec', { endpointId }),
      rpcCall('flow/getDataFlow', { endpointId }),
    ]);
    dispatch(selectEndpointLoaded(spec, flowMap));
    dispatch(refreshHistory());
  };
}
