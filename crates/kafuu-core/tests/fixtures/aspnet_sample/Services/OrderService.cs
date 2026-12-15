using System.ComponentModel.DataAnnotations;
using System.Text.Json.Serialization;
using SampleApi.Data;
using SampleApi.Features.Orders;

namespace SampleApi.Services;

public enum OrderStatus
{
    Pending,
    Paid,
    Shipped,
}

public class CreateOrderDto
{
    [Required]
    [MinLength(3)]
    [JsonPropertyName("orderNumber")]
    public string Number { get; set; } = string.Empty;
}

public interface IOrderService
{
    Task<OrderDto> CreateOrderAsync(CreateOrderDto dto, CancellationToken ct = default);
    Task<bool> PingAsync();
}

public class OrderService : IOrderService
{
    private readonly IUnitOfWork _uow;
    private readonly AppDbContext _db;

    public OrderService(IUnitOfWork uow, AppDbContext db)
    {
        _uow = uow;
        _db = db;
    }

    public async Task<OrderDto> CreateOrderAsync(CreateOrderDto dto, CancellationToken ct = default)
    {
        var order = await _uow.Orders.AddAsync(dto.Number, ct);
        await _db.SaveChangesAsync(ct);
        return order;
    }

    public Task<bool> PingAsync()
    {
        return Task.FromResult(true);
    }
}
