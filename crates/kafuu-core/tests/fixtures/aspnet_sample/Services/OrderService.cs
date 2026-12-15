using SampleApi.Data;
using SampleApi.Features.Orders;

namespace SampleApi.Services;

public record CreateOrderDto(string Number);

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
