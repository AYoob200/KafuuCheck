using MediatR;
using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;
using SampleApi.Features.Orders;
using SampleApi.Services;

namespace SampleApi.Controllers;

[ApiController]
[Authorize]
[Route("api/[controller]")]
public class OrdersController : ControllerBase
{
    private readonly IOrderService _orderService;
    private readonly ISender _mediator;

    public OrdersController(IOrderService orderService, ISender mediator)
    {
        _orderService = orderService;
        _mediator = mediator;
    }

    /// <summary>
    /// Fetch an order by id.
    /// </summary>
    [HttpGet("{id:guid}")]
    public async Task<ActionResult<OrderDto>> GetById(Guid id, [FromQuery] bool includeItems = false, CancellationToken ct = default)
    {
        var result = await _mediator.Send(new GetOrderQuery(id), ct);
        return Ok(result);
    }

    /// <summary>
    /// Create a new order.
    /// </summary>
    [HttpPost("")]
    public async Task<ActionResult<OrderDto>> Create([FromBody] CreateOrderDto dto, CancellationToken ct = default)
    {
        var created = await _orderService.CreateOrderAsync(dto, ct);
        return Ok(created);
    }
}
