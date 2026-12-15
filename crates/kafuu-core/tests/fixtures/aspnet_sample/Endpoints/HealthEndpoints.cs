using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Routing;
using SampleApi.Services;

namespace SampleApi.Endpoints;

public static class HealthEndpoints
{
    public static void MapHealthEndpoints(IEndpointRouteBuilder app)
    {
        var group = app.MapGroup("/api/health");
        group.MapGet("/live", async (IOrderService svc) => await svc.PingAsync());
    }
}
